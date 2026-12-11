//! An Ogg Opus muxer (RFC 3533 pages, RFC 7845 Opus mapping): what the downloader writes after
//! taking the Opus packets out of YouTube's WebM, so no ffmpeg is needed.

/// Ogg's CRC-32: polynomial 0x04c11db7, initial value 0, not reflected, no final xor.
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 { (r << 1) ^ 0x04c1_1db7 } else { r << 1 };
            }
            *slot = r;
        }
        t
    });
    data.iter().fold(0u32, |crc, &b| (crc << 8) ^ table[((crc >> 24) as u8 ^ b) as usize])
}

/// Samples (at 48 kHz) in one Opus packet, from its TOC byte (RFC 6716 §3.1). 0 if malformed.
pub fn opus_packet_samples(packet: &[u8]) -> u64 {
    let Some(&toc) = packet.first() else { return 0 };
    let config = toc >> 3;
    let frame: u64 = match config {
        0..=11 => [480, 960, 1920, 2880][(config % 4) as usize],
        12..=15 => [480, 960][(config % 2) as usize],
        _ => [120, 240, 480, 960][(config % 4) as usize],
    };
    let frames: u64 = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => match packet.get(1) {
            Some(b) => (b & 0x3f) as u64,
            None => return 0,
        },
    };
    // A packet holds at most 120 ms.
    (frame * frames).min(5760)
}

/// Pre-skip in samples, from an `OpusHead` packet.
pub fn opus_head_pre_skip(head: &[u8]) -> Option<u16> {
    if head.len() >= 19 && &head[..8] == b"OpusHead" { Some(u16::from_le_bytes([head[10], head[11]])) } else { None }
}

/// A minimal `OpusHead` for when a container carries no codec private data.
pub fn opus_head(channels: u8, input_rate: u32, pre_skip: u16) -> Vec<u8> {
    let mut h = b"OpusHead".to_vec();
    h.push(1);
    h.push(channels.max(1));
    h.extend_from_slice(&pre_skip.to_le_bytes());
    h.extend_from_slice(&input_rate.to_le_bytes());
    h.extend_from_slice(&0i16.to_le_bytes());
    h.push(0); // mapping family 0 (mono/stereo)
    h
}

/// An `OpusTags` packet with the vendor string and no comments (tags are written after, by lofty).
pub fn opus_tags(vendor: &str) -> Vec<u8> {
    let mut t = b"OpusTags".to_vec();
    t.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    t.extend_from_slice(vendor.as_bytes());
    t.extend_from_slice(&0u32.to_le_bytes());
    t
}

const FLAG_CONTINUED: u8 = 0x01;
const FLAG_BOS: u8 = 0x02;
const FLAG_EOS: u8 = 0x04;

/// Writes one logical Ogg stream.
pub struct OggWriter {
    out: Vec<u8>,
    serial: u32,
    seq: u32,
    lacing: Vec<u8>,
    body: Vec<u8>,
    /// Granule of the last packet completed on the page being built, if any.
    page_granule: Option<i64>,
    /// The page being built starts in the middle of a packet.
    continued: bool,
    /// Samples on the current page, to cut pages at about a second.
    page_samples: u64,
}

impl OggWriter {
    pub fn new(serial: u32) -> Self {
        Self {
            out: Vec::new(),
            serial,
            seq: 0,
            lacing: Vec::new(),
            body: Vec::new(),
            page_granule: None,
            continued: false,
            page_samples: 0,
        }
    }

    /// Adds a packet that completes at `granule`. `samples` only steers page size.
    pub fn packet(&mut self, data: &[u8], granule: i64, samples: u64) {
        if self.page_samples >= 48_000 && !self.lacing.is_empty() {
            self.flush(0);
        }
        let mut rest = data;
        let mut started = false;
        loop {
            if self.lacing.len() == 255 {
                self.flush(0);
                // If this packet is already part-written, the next page continues it.
                self.continued = started;
            }
            started = true;
            let n = rest.len().min(255);
            self.lacing.push(n as u8);
            self.body.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            if n < 255 {
                break;
            }
        }
        self.page_granule = Some(granule);
        self.page_samples += samples;
    }

    /// Ends the current page. Header packets get their own pages (RFC 7845 §3).
    pub fn flush(&mut self, extra_flags: u8) {
        if self.lacing.is_empty() && extra_flags & FLAG_EOS == 0 {
            return;
        }
        let mut flags = extra_flags;
        if self.continued {
            flags |= FLAG_CONTINUED;
        }
        if self.seq == 0 {
            flags |= FLAG_BOS;
        }
        let granule = self.page_granule.unwrap_or(-1);
        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0);
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&self.serial.to_le_bytes());
        self.out.extend_from_slice(&self.seq.to_le_bytes());
        self.out.extend_from_slice(&[0; 4]);
        self.out.push(self.lacing.len() as u8);
        self.out.extend_from_slice(&self.lacing);
        self.out.extend_from_slice(&self.body);
        let crc = crc32(&self.out[start..]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.seq += 1;
        self.lacing.clear();
        self.body.clear();
        self.page_granule = None;
        self.continued = false;
        self.page_samples = 0;
    }

    /// Writes the last page with the end-of-stream flag and returns the file.
    pub fn finish(mut self) -> Vec<u8> {
        self.flush(FLAG_EOS);
        self.out
    }
}

/// An Ogg Opus file from an `OpusHead`, the packets in order, and samples to trim from the end
/// (WebM's DiscardPadding).
pub fn mux_opus(head: &[u8], packets: &[Vec<u8>], end_trim: u64, serial: u32, vendor: &str) -> Vec<u8> {
    let mut w = OggWriter::new(serial);
    w.packet(head, 0, 0);
    w.flush(0);
    w.packet(&opus_tags(vendor), 0, 0);
    w.flush(0);
    let total: u64 = packets.iter().map(|p| opus_packet_samples(p)).sum();
    let mut granule: u64 = 0;
    for (i, p) in packets.iter().enumerate() {
        let n = opus_packet_samples(p);
        granule += n;
        // The final granule is the stream's true end (RFC 7845 §4.4), trimming padding.
        let g = if i + 1 == packets.len() { total.saturating_sub(end_trim) } else { granule };
        w.packet(p, g as i64, n);
    }
    w.finish()
}

/// One parsed page, for tests and sanity checks.
#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    pub flags: u8,
    pub granule: i64,
    pub seq: u32,
    pub lacing: Vec<u8>,
    pub crc_ok: bool,
    pub body_len: usize,
}

/// Splits an Ogg byte stream into pages.
pub fn parse_pages(data: &[u8]) -> Result<Vec<PageInfo>, String> {
    let mut pages = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let h = data.get(pos..pos + 27).ok_or("truncated page header")?;
        if &h[..4] != b"OggS" {
            return Err(format!("no capture pattern at {pos}"));
        }
        let n = h[26] as usize;
        let lacing = data.get(pos + 27..pos + 27 + n).ok_or("truncated lacing")?.to_vec();
        let body_len: usize = lacing.iter().map(|&l| l as usize).sum();
        let end = pos + 27 + n + body_len;
        let mut page = data.get(pos..end).ok_or("truncated body")?.to_vec();
        let stored = u32::from_le_bytes([page[22], page[23], page[24], page[25]]);
        page[22..26].fill(0);
        pages.push(PageInfo {
            flags: h[5],
            granule: i64::from_le_bytes(h[6..14].try_into().unwrap()),
            seq: u32::from_le_bytes(h[18..22].try_into().unwrap()),
            lacing,
            crc_ok: crc32(&page) == stored,
            body_len,
        });
        pos = end;
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_ogg_check_value() {
        // CRC-32 poly 0x04c11db7, init 0, no reflection, no xorout ("123456789"); checked
        // against a real Ogg page.
        assert_eq!(crc32(b"123456789"), 0x89A1_897F);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn toc_durations() {
        assert_eq!(opus_packet_samples(&[31 << 3]), 960); // CELT FB 20 ms
        assert_eq!(opus_packet_samples(&[(16 << 3)]), 120); // CELT 2.5 ms
        assert_eq!(opus_packet_samples(&[(3 << 3)]), 2880); // SILK 60 ms
        assert_eq!(opus_packet_samples(&[(13 << 3)]), 960); // Hybrid 20 ms
        assert_eq!(opus_packet_samples(&[(31 << 3) | 1]), 1920); // two frames
        assert_eq!(opus_packet_samples(&[(31 << 3) | 3, 3]), 2880); // code 3, three frames
        assert_eq!(opus_packet_samples(&[(3 << 3) | 3, 5]), 5760); // capped at 120 ms
        assert_eq!(opus_packet_samples(&[]), 0);
    }

    #[test]
    fn head_and_tags() {
        let h = opus_head(2, 48000, 312);
        assert_eq!(h.len(), 19);
        assert_eq!(opus_head_pre_skip(&h), Some(312));
        let t = opus_tags("Prune");
        assert_eq!(&t[..8], b"OpusTags");
        assert_eq!(t.len(), 8 + 4 + 5 + 4);
    }

    #[test]
    fn page_layout_and_granules() {
        let head = opus_head(2, 48000, 312);
        // 120 packets of 20 ms (2.4 s): pages cut at ~1 s.
        let packets: Vec<Vec<u8>> = (0..120).map(|i| vec![31 << 3; 10 + (i % 300)]).collect();
        let out = mux_opus(&head, &packets, 100, 7, "Prune");
        let pages = parse_pages(&out).unwrap();
        assert!(pages.iter().all(|p| p.crc_ok));
        assert_eq!(pages[0].flags, FLAG_BOS);
        assert_eq!(pages[0].granule, 0);
        assert_eq!(pages[0].lacing, vec![19]);
        assert_eq!(pages[1].granule, 0);
        assert_eq!(pages.iter().map(|p| p.seq).collect::<Vec<_>>(), (0..pages.len() as u32).collect::<Vec<_>>());
        let audio = &pages[2..];
        assert!(audio.len() >= 3);
        // Each full page holds 50 packets (48000 samples), the granule counts all samples so far.
        assert_eq!(audio[0].granule, 48_000);
        assert_eq!(audio[1].granule, 96_000);
        let last = audio.last().unwrap();
        assert_eq!(last.flags & FLAG_EOS, FLAG_EOS);
        assert_eq!(last.granule, 120 * 960 - 100);
    }

    #[test]
    fn packet_spanning_pages_and_255_multiples() {
        let mut w = OggWriter::new(1);
        w.packet(&[1; 19], 0, 0);
        w.flush(0);
        // 255 * 300 bytes needs 301 lacing values (the last a 0): spans two pages.
        let big = vec![(31u8) << 3; 255 * 300];
        w.packet(&big, 960, 960);
        let out = w.finish();
        let pages = parse_pages(&out).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[1].lacing.len(), 255);
        assert_eq!(pages[1].granule, -1, "no packet completes on the first page of the span");
        assert_eq!(pages[2].flags & FLAG_CONTINUED, FLAG_CONTINUED);
        assert_eq!(*pages[2].lacing.last().unwrap(), 0);
        assert_eq!(pages[2].granule, 960);
        assert_eq!(pages[1].body_len + pages[2].body_len, 255 * 300);
    }
}
