//! LRC: plain, synced, and enhanced (word-synced) LRC. Ported from `lrc.go`.

use std::sync::LazyLock;

use regex::Regex;

use crate::error::Error;
use crate::types::{Line, Lyrics, Seconds, SourceFormat, Word, sort_lines, to_ms, trim_words};

/// The most a provider response or parser input may be.
pub const MAX_SOURCE_BYTES: usize = 512 << 10;
/// The most a sidecar file next to the track may be.
pub const MAX_SIDECAR_BYTES: u64 = 256 << 10;
pub const MAX_LINES: usize = 2000;
pub const MAX_WORDS: usize = 16000;

static ENHANCED_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<\d+:\d+(?::\d+)?(?:[.,]\d+)?>").unwrap());

pub(crate) const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// Checks the size and encoding of parser input and drops a UTF-8 byte order mark.
pub(crate) fn decode(data: &[u8]) -> Result<&str, Error> {
    if data.len() > MAX_SOURCE_BYTES {
        return Err(Error::TooLarge);
    }
    let data = data.strip_prefix(UTF8_BOM).unwrap_or(data);
    std::str::from_utf8(data).map_err(|_| Error::Encoding)
}

/// Plain, synced, or enhanced (word-synced) LRC.
pub fn parse_lrc(data: &[u8]) -> Result<Lyrics, Error> {
    let text = decode(data)?;

    let mut lines: Vec<Line> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut offset: Seconds = 0.0;
    let mut length: Seconds = 0.0;
    let mut expanded_bytes = 0usize;
    let mut expanded_words = 0usize;

    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r');
        let (stamps, rest) = split_timestamps(raw);

        if stamps.is_empty() {
            if let Some((name, value)) = meta_tag(raw) {
                match name.as_str() {
                    "offset" => offset = parse_offset(&value),
                    "length" => length = parse_stamp(&value).unwrap_or(0.0),
                    _ => {}
                }
                continue;
            }
            let body = strip_enhanced(raw);
            let body = body.trim();
            if !body.is_empty() {
                plain.push(body.to_string());
            }
            if plain.len() > MAX_LINES {
                return Err(Error::TooLarge);
            }
            continue;
        }

        let (body, words) = split_words(rest, stamps[0]);
        if !body.is_empty() {
            plain.push(body.clone());
        }
        expanded_bytes += body.len() * stamps.len();
        expanded_words += words.len() * stamps.len();
        if lines.len() + stamps.len() > MAX_LINES
            || plain.len() > MAX_LINES
            || expanded_bytes > MAX_SOURCE_BYTES
            || expanded_words > MAX_WORDS
        {
            return Err(Error::TooLarge);
        }
        for &at in &stamps {
            let mut line = Line { start: at, text: body.clone(), ..Default::default() };
            for word in &words {
                let mut shifted = Word { start: at + (word.start - stamps[0]), end: 0.0, text: word.text.clone() };
                if word.end > word.start {
                    shifted.end = at + (word.end - stamps[0]);
                }
                if !shifted.start.is_finite() || !shifted.end.is_finite() {
                    return Err(Error::Overflow);
                }
                line.words.push(shifted);
            }
            lines.push(line);
        }
    }

    for line in &mut lines {
        line.start = shift(line.start, offset);
        for word in &mut line.words {
            word.start = shift(word.start, offset);
            if word.end > 0.0 {
                word.end = shift(word.end, offset);
            }
        }
    }
    sort_lines(&mut lines);

    Ok(Lyrics {
        synced: lines,
        plain: plain.join("\n"),
        duration_ms: to_ms(length),
        source: SourceFormat::Lrc,
        ..Default::default()
    })
}

fn shift(value: Seconds, offset: Seconds) -> Seconds {
    let shifted = value - offset;
    if !shifted.is_finite() {
        return value;
    }
    shifted.max(0.0)
}

fn split_timestamps(line: &str) -> (Vec<Seconds>, &str) {
    let mut stamps = Vec::new();
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if !trimmed.starts_with('[') {
            break;
        }
        let Some(end) = trimmed.find(']') else { break };
        let Some(at) = parse_stamp(&trimmed[1..end]) else { break };
        stamps.push(at);
        rest = &trimmed[end + 1..];
    }
    if stamps.is_empty() {
        return (stamps, line);
    }
    (stamps, rest)
}

/// Go's strconv.ParseFloat for the forms stamps use: decimal, with optional sign and exponent.
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    s.parse::<f64>().ok()
}

/// `mm:ss`, `mm:ss.xx`, `hh:mm:ss.xxx` (a comma works as the decimal point too).
pub(crate) fn parse_stamp(s: &str) -> Option<Seconds> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut total: Seconds = 0.0;
    for (i, part) in parts.iter().enumerate() {
        let part = if i == parts.len() - 1 {
            part.replacen(',', ".", 1)
        } else if part.contains(['.', ',']) {
            return None;
        } else {
            part.to_string()
        };
        let value = parse_float(&part)?;
        if value < 0.0 || value.is_nan() || value.is_infinite() {
            return None;
        }
        total = total * 60.0 + value;
    }
    total.is_finite().then_some(total)
}

fn meta_tag(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') || trimmed.len() < 2 {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let (name, value) = inner.split_once(':')?;
    Some((name.trim().to_lowercase(), value.trim().to_string()))
}

fn parse_offset(value: &str) -> Seconds {
    let value = value.trim();
    let value = value.strip_prefix('+').unwrap_or(value);
    match parse_float(value) {
        Some(ms) if ms.is_finite() => ms / 1000.0,
        _ => 0.0,
    }
}

pub(crate) fn strip_enhanced(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('<') {
        return std::borrow::Cow::Borrowed(s);
    }
    ENHANCED_TAG.replace_all(s, "")
}

fn split_words(text: &str, start: Seconds) -> (String, Vec<Word>) {
    let tags: Vec<(usize, usize)> = ENHANCED_TAG.find_iter(text).map(|m| (m.start(), m.end())).collect();
    if tags.is_empty() {
        return (text.trim().to_string(), Vec::new());
    }
    let body = strip_enhanced(text).trim().to_string();
    let mut words = Vec::new();
    let mut previous = 0;
    let mut at = start;
    for (from, to) in tags {
        let next = parse_stamp(&text[from + 1..to - 1]);
        let Some(next) = next.filter(|next| *next >= at) else {
            return (body, Vec::new());
        };
        if from > previous {
            words.push(Word { start: at, end: next, text: text[previous..from].to_string() });
        }
        at = next;
        previous = to;
    }
    if previous < text.len() {
        words.push(Word { start: at, end: 0.0, text: text[previous..].to_string() });
    }
    (body, trim_words(words))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn nearly(a: Seconds, b: Seconds) -> bool {
        let diff = a - b;
        diff < 0.0005 && diff > -0.0005
    }

    pub(crate) fn line(start: Seconds, text: &str) -> Line {
        Line { start, text: text.into(), ..Default::default() }
    }

    pub(crate) fn word(start: Seconds, end: Seconds, text: &str) -> Word {
        Word { start, end, text: text.into() }
    }

    pub(crate) fn wline(start: Seconds, text: &str, words: Vec<Word>) -> Line {
        Line { start, text: text.into(), words, ..Default::default() }
    }

    #[track_caller]
    pub(crate) fn assert_lines(got: &[Line], want: &[Line]) {
        assert_eq!(got.len(), want.len(), "got {} lines, want {}: {got:?}", got.len(), want.len());
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(
                nearly(g.start, w.start) && g.text == w.text,
                "line {i} = {{{} {:?}}}, want {{{} {:?}}}",
                g.start,
                g.text,
                w.start,
                w.text
            );
            assert_eq!(g.words.len(), w.words.len(), "line {i} words = {:?}, want {:?}", g.words, w.words);
            for (j, (gw, ww)) in g.words.iter().zip(&w.words).enumerate() {
                assert!(
                    nearly(gw.start, ww.start) && nearly(gw.end, ww.end) && gw.text == ww.text,
                    "line {i} word {j} = {gw:?}, want {ww:?}"
                );
            }
        }
    }

    #[test]
    fn parse_timestamps() {
        let cases: Vec<(&str, &str, Vec<Line>)> = vec![
            ("minutes and seconds", "[00:11]What a thrill", vec![line(11.0, "What a thrill")]),
            ("centiseconds", "[01:05.30]Crime, it's the way", vec![line(65.30, "Crime, it's the way")]),
            ("milliseconds", "[00:11.820]What a thrill", vec![line(11.82, "What a thrill")]),
            ("comma fraction", "[00:11,82]What a thrill", vec![line(11.82, "What a thrill")]),
            ("hours", "[01:02:03.50]Late", vec![line(3723.50, "Late")]),
            (
                "one line repeated at several times",
                "[00:11.82][01:05.30][02:00.00](Snake Eater)",
                vec![line(11.82, "(Snake Eater)"), line(65.30, "(Snake Eater)"), line(120.0, "(Snake Eater)")],
            ),
            (
                "empty text is an intentional blank",
                "[00:05.00]\n[00:07.00]After",
                vec![line(5.0, ""), line(7.0, "After")],
            ),
            (
                "unsorted input is sorted",
                "[00:20.00]Second\n[00:10.00]First",
                vec![line(10.0, "First"), line(20.0, "Second")],
            ),
            (
                "duplicate timestamps keep source order",
                "[00:10.00]Lead\n[00:10.00]Backing",
                vec![line(10.0, "Lead"), line(10.0, "Backing")],
            ),
            (
                "enhanced word timings are preserved",
                "[00:11.82]<00:11.82>What <00:12.10>a <00:12.50>thrill",
                vec![wline(
                    11.82,
                    "What a thrill",
                    vec![word(11.82, 12.10, "What "), word(12.10, 12.50, "a "), word(12.50, 0.0, "thrill")],
                )],
            ),
            (
                "word offsets and repetitions retain spacing and unicode",
                "[offset:500]\n[00:10][00:20] <00:10>Hello <00:10.250>世<00:10.750>界<00:11> ",
                vec![
                    wline(
                        9.5,
                        "Hello 世界",
                        vec![word(9.5, 9.75, "Hello "), word(9.75, 10.25, "世"), word(10.25, 10.5, "界")],
                    ),
                    wline(
                        19.5,
                        "Hello 世界",
                        vec![word(19.5, 19.75, "Hello "), word(19.75, 20.25, "世"), word(20.25, 20.5, "界")],
                    ),
                ],
            ),
            (
                "invalid word order falls back to line timing",
                "[00:10]<00:12>Hello <00:11>world",
                vec![line(10.0, "Hello world")],
            ),
            (
                "metadata tags are skipped",
                "[ar:Cynthia Harrell]\n[ti:Snake Eater]\n[length:03:24]\n[00:11.82]What a thrill",
                vec![line(11.82, "What a thrill")],
            ),
        ];
        for (name, input, want) in cases {
            let parsed = parse_lrc(input.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_lines(&parsed.synced, &want);
        }
    }

    #[test]
    fn parse_offset_sign() {
        for (name, input, want) in [
            ("positive shifts earlier", "[offset:+500]\n[00:10.00]Line", 9.5),
            ("unsigned is positive", "[offset:500]\n[00:10.00]Line", 9.5),
            ("negative shifts later", "[offset:-500]\n[00:10.00]Line", 10.5),
            ("clamped at zero", "[offset:+5000]\n[00:01.00]Line", 0.0),
        ] {
            let parsed = parse_lrc(input.as_bytes()).unwrap();
            assert_eq!(parsed.synced.len(), 1, "{name}");
            assert!(nearly(parsed.synced[0].start, want), "{name}: {} want {want}", parsed.synced[0].start);
        }
    }

    #[test]
    fn parse_plain_fallback() {
        let parsed = parse_lrc(b"What a thrill\nWith darkness and silence").unwrap();
        assert!(parsed.synced.is_empty());
        assert_eq!(parsed.plain, "What a thrill\nWith darkness and silence");
    }

    #[test]
    fn parse_metadata_only_yields_nothing() {
        let parsed = parse_lrc(b"[ar:Artist]\n[ti:Title]\n[by:Someone]").unwrap();
        assert!(parsed.is_empty(), "got {parsed:?}");
    }

    #[test]
    fn parse_rejects() {
        assert_eq!(parse_lrc(&[0x5b, 0x30, 0x30, 0xff, 0xfe, 0x41]).unwrap_err(), Error::Encoding);
        assert_eq!(parse_lrc("a".repeat(MAX_SOURCE_BYTES + 1).as_bytes()).unwrap_err(), Error::TooLarge);
        assert_eq!(parse_lrc("[00:01.00]x\n".repeat(MAX_LINES + 1).as_bytes()).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn parse_strips_bom() {
        let mut data = UTF8_BOM.to_vec();
        data.extend_from_slice(b"[00:11.82]What a thrill");
        let parsed = parse_lrc(&data).unwrap();
        assert_lines(&parsed.synced, &[line(11.82, "What a thrill")]);
    }

    #[test]
    fn parse_rejects_repeated_word_overflow() {
        let text = format!("[00:00][00:1e308]<00:00>x<00:1{}>", "0".repeat(308));
        assert!(parse_lrc(text.as_bytes()).is_err(), "repeated word timestamp overflow was accepted");
    }

    #[test]
    fn parse_nonfinite_times_remain_serializable() {
        for input in [
            "[NaN:01]Line",
            "[00:+Inf]Line",
            "[1e308:01]Line",
            "[offset:NaN]\n[00:01]Line",
            "[offset:-Inf]\n[00:01]Line",
            "[offset:-1.7976931348623157e308]\n[0:1.7976931348623157e308]Line",
            "[offset:-1.7976931348623157e308]\n[0:0]<0:1.7976931348623157e308>Line",
        ] {
            let parsed = parse_lrc(input.as_bytes()).unwrap();
            let json = serde_json::to_string(&parsed.synced).unwrap();
            assert!(!json.contains("null"), "{input:?} produced unserializable times: {json}");
            for line in &parsed.synced {
                assert!(line.start.is_finite());
                for w in &line.words {
                    assert!(w.start.is_finite() && w.end.is_finite(), "{input:?}");
                }
            }
        }
    }

    #[test]
    fn parse_bounds_expanded_lyrics() {
        for input in [
            format!("{}{}", "[00:01]".repeat(MAX_LINES), "x".repeat(1024)),
            "plain line\n".repeat(MAX_LINES + 1),
            format!("[00:00]{}", "<00:00>x".repeat(MAX_WORDS + 1)),
            format!("{}{}", "[00:00]".repeat(200), "<00:00>x".repeat(100)),
        ] {
            assert_eq!(parse_lrc(input.as_bytes()).unwrap_err(), Error::TooLarge);
        }
    }
}
