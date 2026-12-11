//! Just enough of a WebM (Matroska/EBML) demuxer to take the Opus packets out of YouTube's audio
//! streams: the track's `OpusHead` (CodecPrivate) and every block, in order, with lacing.

const ID_EBML: u32 = 0x1A45_DFA3;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_CODEC_DELAY: u32 = 0x56AA;
const ID_AUDIO: u32 = 0xE1;
const ID_SAMPLING_FREQUENCY: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_TIMECODE: u32 = 0xE7;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_DISCARD_PADDING: u32 = 0x75A2;
/// Segment children that end a Cluster of unknown size.
const SEGMENT_LEVEL: &[u32] =
    &[ID_CLUSTER, 0x1C53_BB6B, 0x1254_C367, 0x1043_A770, 0x1941_A469, 0x114D_9B74, 0x1549_A966, ID_TRACKS];

/// The Opus track of a WebM file.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OpusTrack {
    /// `OpusHead`, when the file carries it (YouTube's always do).
    pub codec_private: Option<Vec<u8>>,
    pub channels: u8,
    pub sample_rate: f64,
    pub codec_delay_ns: u64,
    pub packets: Vec<Vec<u8>>,
    /// The last block's DiscardPadding, nanoseconds of padding to drop from the end.
    pub end_discard_ns: u64,
    /// Cluster timecodes seen, in the segment's timecode units (for checks).
    pub cluster_timecodes: Vec<u64>,
}

pub fn is_webm(data: &[u8]) -> bool {
    data.starts_with(&ID_EBML.to_be_bytes())
}

/// An element ID (marker bit kept), and its length in bytes.
fn read_id(d: &[u8], pos: usize) -> Result<(u32, usize), String> {
    let b = *d.get(pos).ok_or("truncated element id")?;
    let len = b.leading_zeros() as usize + 1;
    if len > 4 {
        return Err(format!("bad element id at {pos}"));
    }
    let bytes = d.get(pos..pos + len).ok_or("truncated element id")?;
    Ok((bytes.iter().fold(0u32, |a, &x| (a << 8) | x as u32), len))
}

/// A variable-length integer with its marker removed; `None` for "unknown" (all ones).
fn read_vint(d: &[u8], pos: usize) -> Result<(Option<u64>, usize), String> {
    let b = *d.get(pos).ok_or("truncated size")?;
    if b == 0 {
        return Err(format!("bad size at {pos}"));
    }
    let len = b.leading_zeros() as usize + 1;
    let bytes = d.get(pos..pos + len).ok_or("truncated size")?;
    let mut v = (b as u64) & ((1u64 << (8 - len)) - 1);
    for &x in &bytes[1..] {
        v = (v << 8) | x as u64;
    }
    let all_ones = (1u64 << (7 * len)) - 1;
    Ok(((v != all_ones).then_some(v), len))
}

struct Header {
    id: u32,
    /// Where the payload starts.
    data: usize,
    /// Where the payload ends (`None`: unknown size).
    end: Option<usize>,
}

fn header(d: &[u8], pos: usize) -> Result<Header, String> {
    let (id, il) = read_id(d, pos)?;
    let (size, sl) = read_vint(d, pos + il)?;
    let data = pos + il + sl;
    let end = match size {
        Some(s) => Some(data.checked_add(s as usize).ok_or("size overflow")?),
        None => None,
    };
    Ok(Header { id, data, end })
}

fn uint(d: &[u8]) -> u64 {
    d.iter().take(8).fold(0, |a, &x| (a << 8) | x as u64)
}

fn sint(d: &[u8]) -> i64 {
    if d.is_empty() {
        return 0;
    }
    let u = uint(d);
    let bits = 8 * d.len().min(8) as u32;
    if bits < 64 && u & (1 << (bits - 1)) != 0 { (u | (!0u64 << bits)) as i64 } else { u as i64 }
}

fn float(d: &[u8]) -> f64 {
    match d.len() {
        4 => f32::from_be_bytes(d.try_into().unwrap()) as f64,
        8 => f64::from_be_bytes(d.try_into().unwrap()),
        _ => 0.0,
    }
}

/// The Opus packets of a WebM file, in decode order.
pub fn demux_opus(d: &[u8]) -> Result<OpusTrack, String> {
    if !is_webm(d) {
        return Err("not a WebM file".into());
    }
    let mut pos = 0;
    let mut out = OpusTrack::default();
    let mut track_no: Option<u64> = None;
    let mut last_discard: u64 = 0;
    while pos < d.len() {
        let h = header(d, pos)?;
        match h.id {
            ID_EBML => pos = h.end.ok_or("EBML header of unknown size")?,
            ID_SEGMENT => {
                let end = h.end.unwrap_or(d.len()).min(d.len());
                let mut p = h.data;
                while p < end {
                    let c = header(d, p)?;
                    match c.id {
                        ID_TRACKS => {
                            let e = c.end.ok_or("Tracks of unknown size")?.min(end);
                            track_no = parse_tracks(d, c.data, e, &mut out)?;
                            p = e;
                        }
                        ID_CLUSTER => {
                            let tn = track_no.ok_or("cluster before an Opus track")?;
                            p = parse_cluster(
                                d,
                                c.data,
                                c.end.map(|e| e.min(end)),
                                end,
                                tn,
                                &mut out,
                                &mut last_discard,
                            )?;
                        }
                        _ => p = c.end.ok_or_else(|| format!("element {:#x} of unknown size", c.id))?,
                    }
                }
                pos = end;
            }
            _ => pos = h.end.ok_or("top-level element of unknown size")?,
        }
    }
    if track_no.is_none() {
        return Err("no Opus track in the WebM file".into());
    }
    out.end_discard_ns = last_discard;
    Ok(out)
}

fn parse_tracks(d: &[u8], start: usize, end: usize, out: &mut OpusTrack) -> Result<Option<u64>, String> {
    let mut p = start;
    while p < end {
        let e = header(d, p)?;
        let e_end = e.end.ok_or("track element of unknown size")?.min(end);
        if e.id == ID_TRACK_ENTRY {
            let (mut number, mut codec, mut kind) = (None, String::new(), 0);
            let mut t = OpusTrack { channels: 2, sample_rate: 48_000.0, ..Default::default() };
            let mut q = e.data;
            while q < e_end {
                let f = header(d, q)?;
                let f_end = f.end.ok_or("track field of unknown size")?.min(e_end);
                let v = &d[f.data..f_end];
                match f.id {
                    ID_TRACK_NUMBER => number = Some(uint(v)),
                    ID_TRACK_TYPE => kind = uint(v),
                    ID_CODEC_ID => codec = String::from_utf8_lossy(v).trim_end_matches('\0').to_owned(),
                    ID_CODEC_PRIVATE => t.codec_private = Some(v.to_vec()),
                    ID_CODEC_DELAY => t.codec_delay_ns = uint(v),
                    ID_AUDIO => {
                        let mut r = f.data;
                        while r < f_end {
                            let a = header(d, r)?;
                            let a_end = a.end.ok_or("audio field of unknown size")?.min(f_end);
                            match a.id {
                                ID_SAMPLING_FREQUENCY => t.sample_rate = float(&d[a.data..a_end]),
                                ID_CHANNELS => t.channels = uint(&d[a.data..a_end]) as u8,
                                _ => {}
                            }
                            r = a_end;
                        }
                    }
                    _ => {}
                }
                q = f_end;
            }
            if codec == "A_OPUS"
                && (kind == 0 || kind == 2)
                && let Some(n) = number
            {
                out.codec_private = t.codec_private;
                out.channels = t.channels;
                out.sample_rate = t.sample_rate;
                out.codec_delay_ns = t.codec_delay_ns;
                return Ok(Some(n));
            }
        }
        p = e_end;
    }
    Ok(None)
}

/// Reads a cluster's blocks; returns where the cluster ended.
fn parse_cluster(
    d: &[u8],
    start: usize,
    end: Option<usize>,
    parent_end: usize,
    track: u64,
    out: &mut OpusTrack,
    last_discard: &mut u64,
) -> Result<usize, String> {
    let limit = end.unwrap_or(parent_end);
    let mut p = start;
    while p < limit {
        let c = header(d, p)?;
        if end.is_none() && SEGMENT_LEVEL.contains(&c.id) {
            return Ok(p);
        }
        let c_end = c.end.ok_or("cluster child of unknown size")?;
        if c_end > d.len() {
            return Err("truncated cluster".into());
        }
        match c.id {
            ID_TIMECODE => out.cluster_timecodes.push(uint(&d[c.data..c_end])),
            ID_SIMPLE_BLOCK => {
                if block(&d[c.data..c_end], track, out)? {
                    *last_discard = 0;
                }
            }
            ID_BLOCK_GROUP => {
                let (mut discard, mut got) = (0i64, false);
                let mut q = c.data;
                while q < c_end {
                    let g = header(d, q)?;
                    let g_end = g.end.ok_or("block group child of unknown size")?.min(c_end);
                    match g.id {
                        ID_BLOCK => got |= block(&d[g.data..g_end], track, out)?,
                        ID_DISCARD_PADDING => discard = sint(&d[g.data..g_end]),
                        _ => {}
                    }
                    q = g_end;
                }
                if got {
                    *last_discard = discard.max(0) as u64;
                }
            }
            _ => {}
        }
        p = c_end;
    }
    Ok(limit)
}

/// Adds a block's frames if it belongs to `track`; returns whether it did.
fn block(b: &[u8], track: u64, out: &mut OpusTrack) -> Result<bool, String> {
    let (tn, l) = read_vint(b, 0)?;
    if tn != Some(track) {
        return Ok(false);
    }
    let flags = *b.get(l + 2).ok_or("truncated block")?;
    let mut p = l + 3;
    let lacing = flags & 0x06;
    if lacing == 0 {
        out.packets.push(b[p..].to_vec());
        return Ok(true);
    }
    let count = *b.get(p).ok_or("truncated lacing")? as usize + 1;
    p += 1;
    let mut sizes = Vec::with_capacity(count);
    match lacing {
        0x02 => {
            for _ in 0..count - 1 {
                let mut s = 0usize;
                loop {
                    let x = *b.get(p).ok_or("truncated xiph lacing")?;
                    p += 1;
                    s += x as usize;
                    if x != 255 {
                        break;
                    }
                }
                sizes.push(s);
            }
        }
        0x06 => {
            let (first, n) = read_vint(b, p)?;
            p += n;
            let mut prev = first.ok_or("bad EBML lacing")? as i64;
            sizes.push(prev as usize);
            for _ in 1..count - 1 {
                let (raw, n) = read_vint(b, p)?;
                p += n;
                let bias = (1i64 << (7 * n - 1)) - 1;
                prev += raw.ok_or("bad EBML lacing")? as i64 - bias;
                if prev < 0 {
                    return Err("negative laced frame size".into());
                }
                sizes.push(prev as usize);
            }
        }
        _ => {
            let each = (b.len() - p) / count;
            sizes.extend(std::iter::repeat_n(each, count - 1));
        }
    }
    let known: usize = sizes.iter().sum();
    let last = (b.len() - p).checked_sub(known).ok_or("laced frames overrun the block")?;
    sizes.push(last);
    for s in sizes {
        out.packets.push(b[p..p + s].to_vec());
        p += s;
    }
    Ok(true)
}

#[cfg(test)]
pub mod build {
    //! A tiny WebM writer for tests.

    pub fn size(n: usize) -> Vec<u8> {
        // Always 8-byte sizes: simple and legal.
        let mut v = (n as u64 | (1u64 << 56)).to_be_bytes().to_vec();
        v[0] = 0x01;
        v
    }

    pub fn el(id: u32, payload: &[u8]) -> Vec<u8> {
        let idb = id.to_be_bytes();
        let skip = idb.iter().position(|&b| b != 0).unwrap_or(3);
        let mut v = idb[skip..].to_vec();
        v.extend(size(payload.len()));
        v.extend_from_slice(payload);
        v
    }

    pub fn unknown(id: u32, payload: &[u8]) -> Vec<u8> {
        let idb = id.to_be_bytes();
        let skip = idb.iter().position(|&b| b != 0).unwrap_or(3);
        let mut v = idb[skip..].to_vec();
        v.push(0xFF);
        v.extend_from_slice(payload);
        v
    }

    pub fn uint_el(id: u32, x: u64) -> Vec<u8> {
        el(id, &x.to_be_bytes())
    }

    pub fn simple_block(track: u8, tc: i16, frames: &[&[u8]], lacing: u8) -> Vec<u8> {
        el(super::ID_SIMPLE_BLOCK, &block_payload(track, tc, frames, lacing))
    }

    pub fn block_payload(track: u8, tc: i16, frames: &[&[u8]], lacing: u8) -> Vec<u8> {
        let mut b = vec![0x80 | track];
        b.extend(tc.to_be_bytes());
        b.push(0x80 | lacing);
        if lacing != 0 {
            b.push(frames.len() as u8 - 1);
        }
        match lacing {
            0x02 => {
                for f in &frames[..frames.len() - 1] {
                    let mut n = f.len();
                    while n >= 255 {
                        b.push(255);
                        n -= 255;
                    }
                    b.push(n as u8);
                }
            }
            0x06 => {
                let first = frames[0].len();
                b.extend([0x40 | (first >> 8) as u8, first as u8]);
                for w in frames[..frames.len() - 1].windows(2) {
                    let diff = w[1].len() as i64 - w[0].len() as i64 + 8191;
                    b.extend([0x40 | (diff >> 8) as u8, diff as u8]);
                }
            }
            _ => {}
        }
        for f in frames {
            b.extend_from_slice(f);
        }
        b
    }

    /// A WebM file with one Opus track and the given clusters of SimpleBlock payloads.
    pub fn webm(head: &[u8], clusters: &[Vec<Vec<u8>>], unknown_sizes: bool) -> Vec<u8> {
        let mut f = el(super::ID_EBML, &[el(0x4282, b"webm"), uint_el(0x4287, 4)].concat());
        let audio = el(
            super::ID_AUDIO,
            &[el(super::ID_SAMPLING_FREQUENCY, &48000f64.to_be_bytes()), uint_el(super::ID_CHANNELS, 2)].concat(),
        );
        let entry = el(
            super::ID_TRACK_ENTRY,
            &[
                uint_el(super::ID_TRACK_NUMBER, 1),
                uint_el(super::ID_TRACK_TYPE, 2),
                el(super::ID_CODEC_ID, b"A_OPUS"),
                el(super::ID_CODEC_PRIVATE, head),
                uint_el(super::ID_CODEC_DELAY, 6_500_000),
                audio,
            ]
            .concat(),
        );
        let mut seg = el(0x1549_A966, &uint_el(0x2AD7B1, 1_000_000));
        seg.extend(el(super::ID_TRACKS, &entry));
        for (i, blocks) in clusters.iter().enumerate() {
            let mut c = uint_el(super::ID_TIMECODE, i as u64 * 1000);
            for b in blocks {
                c.extend(b);
            }
            seg.extend(if unknown_sizes { unknown(super::ID_CLUSTER, &c) } else { el(super::ID_CLUSTER, &c) });
        }
        seg.extend(el(0x1C53_BB6B, &[0xBB, 0x80]));
        f.extend(if unknown_sizes { unknown(super::ID_SEGMENT, &seg) } else { el(super::ID_SEGMENT, &seg) });
        f
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;
    use crate::plugins::downloader::ogg::opus_head;

    fn pkt(n: u8, len: usize) -> Vec<u8> {
        let mut p = vec![31 << 3];
        p.extend(std::iter::repeat_n(n, len - 1));
        p
    }

    #[test]
    fn vints() {
        assert_eq!(read_vint(&[0x81], 0).unwrap(), (Some(1), 1));
        assert_eq!(read_vint(&[0x40, 0x02], 0).unwrap(), (Some(2), 2));
        assert_eq!(read_vint(&[0xFF], 0).unwrap(), (None, 1));
        assert_eq!(read_vint(&[0x01, 0, 0, 0, 0, 0, 1, 0], 0).unwrap(), (Some(256), 8));
        assert_eq!(read_id(&[0x1A, 0x45, 0xDF, 0xA3], 0).unwrap(), (ID_EBML, 4));
        assert_eq!(sint(&[0xFF, 0x38]), -200);
        assert_eq!(sint(&[0x01]), 1);
    }

    #[test]
    fn demuxes_simple_blocks_and_lacing() {
        let head = opus_head(2, 48000, 312);
        let (a, b, c, d, e) = (pkt(1, 30), pkt(2, 300), pkt(3, 7), pkt(4, 40), pkt(5, 41));
        let blocks1 = vec![
            simple_block(1, 0, &[&a], 0),
            simple_block(2, 0, &[&pkt(9, 5)], 0),
            simple_block(1, 20, &[&b, &c, &a], 0x02),
        ];
        let blocks2 = vec![simple_block(1, 0, &[&d, &e, &c], 0x06), simple_block(1, 60, &[&d, &d], 0x04)];
        for unknown_sizes in [false, true] {
            let file = webm(&head, &[blocks1.clone(), blocks2.clone()], unknown_sizes);
            assert!(is_webm(&file));
            let t = demux_opus(&file).unwrap();
            assert_eq!(t.codec_private.as_deref(), Some(&head[..]));
            assert_eq!(t.channels, 2);
            assert_eq!(t.sample_rate, 48000.0);
            assert_eq!(t.codec_delay_ns, 6_500_000);
            assert_eq!(t.cluster_timecodes, vec![0, 1000]);
            assert_eq!(
                t.packets,
                vec![a.clone(), b.clone(), c.clone(), a.clone(), d.clone(), e.clone(), c.clone(), d.clone(), d.clone()]
            );
            assert_eq!(t.end_discard_ns, 0);
        }
    }

    #[test]
    fn block_group_discard_padding() {
        let head = opus_head(2, 48000, 312);
        let a = pkt(1, 20);
        let block = block_payload(1, 0, &[&a], 0);
        // A BlockGroup's Block has the SimpleBlock layout.
        let group =
            el(ID_BLOCK_GROUP, &[el(ID_BLOCK, &block), el(ID_DISCARD_PADDING, &2_000_000i64.to_be_bytes())].concat());
        let file = webm(&head, &[vec![el(ID_SIMPLE_BLOCK, &block), group]], false);
        let t = demux_opus(&file).unwrap();
        assert_eq!(t.packets.len(), 2);
        assert_eq!(t.end_discard_ns, 2_000_000);
    }

    #[test]
    fn rejects_non_webm_and_missing_track() {
        assert!(demux_opus(b"\0\0\0\x20ftypM4A ").is_err());
        let seg = el(
            ID_SEGMENT,
            &el(ID_TRACKS, &el(ID_TRACK_ENTRY, &[uint_el(ID_TRACK_NUMBER, 1), el(ID_CODEC_ID, b"A_VORBIS")].concat())),
        );
        assert!(demux_opus(&[el(ID_EBML, &[]), seg].concat()).is_err());
    }
}
