//! Demux and decode to interleaved `f32` stereo at the output rate, with exact track positions.
//!
//! symphonia demuxes WebM and (fragmented) MP4 and decodes AAC; Opus goes through `opuscule`.
//! Seeks are sample-accurate: the demuxer seeks a little early (Opus needs pre-roll) and the
//! decoded audio before the target is dropped.

mod opus;
mod resample;

use crate::CodecHint;
use crate::source::{INTERRUPTED, SourceError, SourceReader};
use opus::OpusDecoder;
use resample::Resampler;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, CODEC_TYPE_OPUS, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("unsupported stream: {0}")]
    Unsupported(String),
    #[error("couldn't decode the stream: {0}")]
    Format(String),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("i/o error: {0}")]
    Io(String),
    /// A blocked read was interrupted (to seek). Not an error in itself.
    #[error("interrupted")]
    Interrupted,
}

impl From<SymError> for DecodeError {
    fn from(e: SymError) -> Self {
        match e {
            SymError::IoError(io) => {
                if let Some(src) = io.get_ref().and_then(|r| r.downcast_ref::<SourceError>()) {
                    return DecodeError::Source(src.clone());
                }
                if io.to_string() == INTERRUPTED {
                    DecodeError::Interrupted
                } else {
                    DecodeError::Io(io.to_string())
                }
            }
            SymError::Unsupported(m) => DecodeError::Unsupported(m.into()),
            other => DecodeError::Format(other.to_string()),
        }
    }
}

enum Codec {
    Opus(Box<OpusDecoder>),
    Sym {
        dec: Box<dyn Decoder>,
        buf: Option<SampleBuffer<f32>>,
    },
}

pub struct TrackDecoder {
    reader: SourceReader,
    hint: CodecHint,
    format: Box<dyn FormatReader>,
    track_id: u32,
    time_base: Option<TimeBase>,
    codec: Codec,
    src_rate: u32,
    out_rate: u32,
    duration: Option<f64>,
    /// Encoder delay subtracted from packet timestamps (Opus pre-skip).
    codec_delay: f64,
    resampler: Option<Resampler>,
    /// Drop decoded audio before this track time (after a seek).
    discard_until: Option<f64>,
    /// Track time of the next output frame (`None` until the first frame after open or seek).
    next_pos: Option<f64>,
    seek_base: f64,
    scratch: Vec<f32>,
    eos: bool,
}

fn is_mp4(reader: &SourceReader) -> bool {
    let mut head = [0u8; 8];
    let mut r = reader.clone();
    r.read_exact(&mut head).is_ok() && &head[4..8] == b"ftyp"
}

/// Encoder priming from an MP4 edit list (`elst` media_time, in samples), which symphonia 0.5
/// doesn't apply. YouTube's AAC streams start 1600 samples (36 ms) in.
fn mp4_priming(reader: &SourceReader) -> Option<u64> {
    let mut head = vec![0u8; 64 * 1024];
    let mut r = reader.clone();
    let mut n = 0;
    while n < head.len() {
        match r.read(&mut head[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    let head = &head[..n];
    let i = head.windows(4).position(|w| w == b"elst")?;
    let body = head.get(i + 4..)?;
    let version = *body.first()?;
    let count = u32::from_be_bytes(body.get(4..8)?.try_into().ok()?);
    if count == 0 || count > 4 {
        return None;
    }
    let media_time = if version == 1 {
        i64::from_be_bytes(body.get(16..24)?.try_into().ok()?)
    } else {
        i64::from(i32::from_be_bytes(body.get(12..16)?.try_into().ok()?))
    };
    (media_time > 0 && media_time < 48_000).then_some(media_time as u64)
}

fn probe(reader: &SourceReader, hint: CodecHint) -> Result<Box<dyn FormatReader>, DecodeError> {
    let mp4 = hint == CodecHint::Aac || is_mp4(reader);
    let mut h = Hint::new();
    match hint {
        CodecHint::Opus => {
            h.with_extension("webm");
        }
        CodecHint::Aac => {
            h.with_extension("m4a");
        }
        CodecHint::Unknown => {}
    }
    let fresh = reader.clone();
    let seekable: Arc<AtomicBool> = fresh.seekable_flag();
    // See SourceReader::seekable_flag: fragmented MP4 probes as unseekable.
    seekable.store(!mp4, Ordering::Relaxed);
    let mss = MediaSourceStream::new(Box::new(fresh), MediaSourceStreamOptions::default());
    let opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed =
        symphonia::default::get_probe().format(&h, mss, &opts, &MetadataOptions::default());
    seekable.store(true, Ordering::Relaxed);
    match probed {
        Ok(p) => Ok(p.format),
        Err(e) if mp4 => {
            // A regular MP4 with its moov atom at the end needs a seekable probe.
            tracing::debug!("unseekable MP4 probe failed ({e}); retrying seekable");
            let mss = MediaSourceStream::new(
                Box::new(reader.clone()),
                MediaSourceStreamOptions::default(),
            );
            Ok(symphonia::default::get_probe()
                .format(&h, mss, &opts, &MetadataOptions::default())?
                .format)
        }
        Err(e) => Err(e.into()),
    }
}

impl TrackDecoder {
    /// Probes the stream (blocking until its header arrives) and sets up the decoder.
    pub fn open(reader: SourceReader, hint: CodecHint, out_rate: u32) -> Result<Self, DecodeError> {
        let format = probe(&reader, hint)?;
        let track = format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| DecodeError::Unsupported("no audio track".into()))?;
        let params = track.codec_params.clone();
        let track_id = track.id;
        let (codec, src_rate, codec_delay) = if params.codec == CODEC_TYPE_OPUS {
            let dec = OpusDecoder::new(params.extra_data.as_deref().unwrap_or_default())?;
            let delay = dec.pre_skip as f64 / 48_000.0;
            (Codec::Opus(Box::new(dec)), 48_000, delay)
        } else {
            let dec = symphonia::default::get_codecs().make(&params, &DecoderOptions::default())?;
            let rate = params
                .sample_rate
                .ok_or_else(|| DecodeError::Format("stream has no sample rate".into()))?;
            let priming = if is_mp4(&reader) {
                mp4_priming(&reader).unwrap_or(0)
            } else {
                0
            };
            (
                Codec::Sym { dec, buf: None },
                rate,
                priming as f64 / f64::from(rate),
            )
        };
        let duration = match (params.n_frames, params.time_base) {
            (Some(n), Some(tb)) if n > 0 => Some(time_secs(tb.calc_time(n))),
            (Some(n), None) if n > 0 => Some(n as f64 / f64::from(src_rate)),
            _ => None,
        };
        let resampler = if src_rate != out_rate {
            Some(Resampler::new(src_rate, out_rate).ok_or_else(|| {
                DecodeError::Unsupported(format!("can't resample {src_rate} Hz to {out_rate} Hz"))
            })?)
        } else {
            None
        };
        Ok(Self {
            reader,
            hint,
            format,
            track_id,
            time_base: params.time_base,
            codec,
            src_rate,
            out_rate,
            duration,
            codec_delay,
            resampler,
            // Drops encoder priming before time 0 (MP4 edit list; Opus pre-skip is done by then).
            discard_until: Some(0.0),
            next_pos: None,
            seek_base: 0.0,
            scratch: Vec::with_capacity(16_384),
            eos: false,
        })
    }

    /// Track length in seconds, when the container says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    pub fn source_rate(&self) -> u32 {
        self.src_rate
    }

    /// Track time of the next frame [`next_chunk`](Self::next_chunk) will produce.
    pub fn position(&self) -> f64 {
        self.next_pos.unwrap_or(self.seek_base)
    }

    /// Sample-accurate seek. Past the end, the next read reports the end of the stream.
    pub fn seek(&mut self, target: f64) -> Result<(), DecodeError> {
        let target = target.max(0.0);
        self.reset_codec();
        self.eos = false;
        self.next_pos = None;
        self.seek_base = target;
        self.discard_until = Some(target);
        if target == 0.0 && self.codec_delay == 0.0 {
            // Seeking home: rebuild so we start exactly like a fresh open.
            return self.rebuild_at(0.0);
        }
        let preroll = if matches!(self.codec, Codec::Opus(_)) {
            0.08
        } else {
            0.0
        };
        let to = (target - preroll).max(0.0);
        match self
            .format
            .seek(SeekMode::Accurate, seek_to(to, self.track_id))
        {
            Ok(_) => Ok(()),
            Err(SymError::SeekError(_)) if self.duration.is_some_and(|d| target >= d) => {
                self.eos = true;
                Ok(())
            }
            Err(e) => {
                tracing::debug!("in-place seek failed ({e}); reopening the demuxer");
                self.rebuild_at(to)
            }
        }
    }

    fn rebuild_at(&mut self, to: f64) -> Result<(), DecodeError> {
        self.format = probe(&self.reader, self.hint)?;
        if to > 0.0 {
            match self
                .format
                .seek(SeekMode::Accurate, seek_to(to, self.track_id))
            {
                Ok(_) => {}
                Err(SymError::SeekError(_)) => self.eos = true,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn reset_codec(&mut self) {
        match &mut self.codec {
            Codec::Opus(d) => d.reset(),
            Codec::Sym { dec, .. } => dec.reset(),
        }
        if let Some(r) = &mut self.resampler {
            r.reset();
        }
    }

    /// Decodes at least one packet and appends interleaved stereo at the output rate to `out`.
    /// Returns the track time of the first appended frame, or `None` at the end of the stream.
    /// It may append nothing (and return the current position) while dropping pre-seek audio.
    pub fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<Option<f64>, DecodeError> {
        if self.eos {
            return Ok(None);
        }
        let start_len = out.len();
        let pos_before = self.position();
        let packet = match self.format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.eos = true;
                if let Some(r) = &mut self.resampler {
                    r.flush(out);
                }
                self.advance(out.len() - start_len);
                return Ok(if out.len() > start_len {
                    Some(pos_before)
                } else {
                    None
                });
            }
            Err(SymError::ResetRequired) => {
                self.reset_codec();
                return Ok(Some(pos_before));
            }
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != self.track_id {
            return Ok(Some(pos_before));
        }
        let pkt_time = self
            .time_base
            .map_or(packet.ts() as f64 / f64::from(self.src_rate), |tb| {
                time_secs(tb.calc_time(packet.ts()))
            });

        self.scratch.clear();
        let mut first_time = pkt_time - self.codec_delay;
        match &mut self.codec {
            Codec::Opus(dec) => {
                let (_, dropped) = dec.decode(&packet.data, &mut self.scratch)?;
                first_time += dropped as f64 / 48_000.0;
            }
            Codec::Sym { dec, buf } => match dec.decode(&packet) {
                Ok(audio) => {
                    let spec = *audio.spec();
                    let frames = audio.frames();
                    if buf
                        .as_ref()
                        .is_none_or(|b| b.capacity() < frames * spec.channels.count())
                    {
                        *buf = Some(SampleBuffer::new(audio.capacity() as u64, spec));
                    }
                    let b = buf.as_mut().expect("just set");
                    b.copy_interleaved_ref(audio);
                    let ch = spec.channels.count().max(1);
                    let trim_start = (packet.trim_start() as usize).min(frames);
                    let trim_end = (packet.trim_end() as usize).min(frames - trim_start);
                    first_time += trim_start as f64 / f64::from(self.src_rate);
                    for f in b
                        .samples()
                        .chunks_exact(ch)
                        .skip(trim_start)
                        .take(frames - trim_start - trim_end)
                    {
                        let l = f[0];
                        let r = if ch > 1 { f[1] } else { l };
                        self.scratch.push(if l.is_finite() { l } else { 0.0 });
                        self.scratch.push(if r.is_finite() { r } else { 0.0 });
                    }
                }
                Err(SymError::DecodeError(e)) => {
                    tracing::debug!("skipping a damaged packet: {e}");
                    return Ok(Some(pos_before));
                }
                Err(e) => return Err(e.into()),
            },
        }

        // Drop audio before a seek target.
        let mut skip = 0usize;
        if let Some(target) = self.discard_until {
            let frames = self.scratch.len() / 2;
            let k = ((target - first_time) * f64::from(self.src_rate))
                .ceil()
                .max(0.0) as usize;
            if k >= frames {
                return Ok(Some(pos_before));
            }
            skip = k;
            first_time += k as f64 / f64::from(self.src_rate);
            self.discard_until = None;
        }
        if self.next_pos.is_none() {
            self.next_pos = Some(first_time.max(0.0));
        }
        let pos = self.position();
        let kept = &self.scratch[skip * 2..];
        match &mut self.resampler {
            Some(r) => r.push(kept, out),
            None => out.extend_from_slice(kept),
        }
        self.advance(out.len() - start_len);
        Ok(Some(pos))
    }

    fn advance(&mut self, samples: usize) {
        if let Some(p) = &mut self.next_pos {
            *p += (samples / 2) as f64 / f64::from(self.out_rate);
        }
    }
}

fn seek_to(secs: f64, track_id: u32) -> SeekTo {
    SeekTo::Time {
        time: Time::from(secs),
        track_id: Some(track_id),
    }
}

fn time_secs(t: Time) -> f64 {
    t.seconds as f64 + t.frac
}
