//! Opus packets through `opuscule` (symphonia has no Opus decoder), as Rune's clip decoder does:
//! `OpusHead` from the track's codec private data, pre-skip and output gain (RFC 7845 §5.1).

use super::DecodeError;

pub(crate) struct OpusDecoder {
    decoder: opuscule::Decoder,
    layout: opuscule::Channels,
    pub(crate) channels: usize,
    pub(crate) pre_skip: usize,
    skip_remaining: usize,
    gain: f32,
    buffer: Vec<f32>,
}

impl OpusDecoder {
    pub(crate) fn new(head: &[u8]) -> Result<Self, DecodeError> {
        if head.len() < 19 || &head[..8] != b"OpusHead" {
            return Err(DecodeError::Format(
                "Opus track without an OpusHead header".into(),
            ));
        }
        let channels = usize::from(head[9]);
        if head[18] != 0 || !(1..=2).contains(&channels) {
            return Err(DecodeError::Unsupported(format!(
                "Opus with {channels} channels (mapping family {}) isn't supported",
                head[18]
            )));
        }
        let pre_skip = usize::from(u16::from_le_bytes([head[10], head[11]]));
        let gain_db = f32::from(i16::from_le_bytes([head[16], head[17]])) / 256.0;
        let layout = if channels == 1 {
            opuscule::Channels::Mono
        } else {
            opuscule::Channels::Stereo
        };
        Ok(Self {
            decoder: opuscule::Decoder::new(opuscule::SampleRate::Hz48000, layout),
            layout,
            channels,
            pre_skip,
            skip_remaining: pre_skip,
            gain: 10f32.powf(gain_db / 20.0),
            // 120 ms at 48 kHz: the longest Opus packet.
            buffer: vec![0.0; 5_760 * channels],
        })
    }

    /// Fresh decoder state after a seek. Pre-skip only applies at the very start of the stream;
    /// after a seek the caller discards up to the target time instead.
    pub(crate) fn reset(&mut self) {
        self.decoder = opuscule::Decoder::new(opuscule::SampleRate::Hz48000, self.layout);
        self.skip_remaining = 0;
    }

    /// Decodes one packet, appending interleaved stereo to `out`. Returns `(frames appended,
    /// frames dropped as pre-skip)`.
    pub(crate) fn decode(
        &mut self,
        packet: &[u8],
        out: &mut Vec<f32>,
    ) -> Result<(usize, usize), DecodeError> {
        let frames = match self.decoder.decode(Some(packet), &mut self.buffer, false) {
            Ok(f) => f,
            // A damaged packet: skip it like symphonia's decoders do.
            Err(opuscule::Error::InvalidPacket) => return Ok((0, 0)),
            Err(e) => return Err(DecodeError::Format(format!("Opus decode error: {e}"))),
        };
        let dropped = self.skip_remaining.min(frames);
        self.skip_remaining -= dropped;
        let ch = self.channels;
        for f in dropped..frames {
            let (l, r) = if ch == 1 {
                let s = self.buffer[f];
                (s, s)
            } else {
                (self.buffer[f * 2], self.buffer[f * 2 + 1])
            };
            out.push(clean(l * self.gain));
            out.push(clean(r * self.gain));
        }
        Ok((frames - dropped, dropped))
    }
}

fn clean(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}
