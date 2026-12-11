//! Lyricsfile 1.0 YAML, read with a strict subset of YAML and written back out. Ported from
//! `lyricsfile.go`, which used gopkg.in/yaml.v3; this port builds a node tree from yaml-rust2's
//! events and resolves plain scalars the way yaml.v3 does.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::TScalarStyle;

use crate::error::Error;
use crate::lrc::{MAX_LINES, MAX_WORDS, decode};
use crate::types::{Line, Lyrics, Seconds, SourceFormat, Word, join_words, milliseconds, sort_lines};

const MAX_BUILD_DEPTH: usize = 1000;

#[derive(Debug)]
enum Kind {
    Scalar { value: String, tag: &'static str },
    Mapping(Vec<Node>),
    Sequence(Vec<Node>),
    Alias,
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    /// The explicit or resolved tag: `!!str`, `!!map`, ... or a custom one.
    tag: String,
    anchored: bool,
}

const YAML_TAG_PREFIX: &str = "tag:yaml.org,2002:";

fn explicit_tag(tag: &Option<Tag>) -> Option<String> {
    let tag = tag.as_ref()?;
    if tag.handle == YAML_TAG_PREFIX {
        return Some(format!("!!{}", tag.suffix));
    }
    if tag.handle == "!" && tag.suffix.is_empty() {
        // The non-specific "!" tag: a string for scalars, the kind's own tag otherwise.
        return None;
    }
    Some(format!("{}{}", tag.handle, tag.suffix))
}

static YAML_FLOAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$").unwrap());
static YAML_TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}([Tt ].*)?$").unwrap());

/// yaml.v3's implicit tag for a plain scalar.
fn resolve_plain(value: &str) -> &'static str {
    match value {
        "" | "~" | "null" | "Null" | "NULL" => return "!!null",
        "true" | "True" | "TRUE" | "false" | "False" | "FALSE" => return "!!bool",
        ".nan" | ".NaN" | ".NAN" | ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" | "-.inf" | "-.Inf"
        | "-.INF" => return "!!float",
        "<<" => return "!!merge",
        _ => {}
    }
    let first = value.as_bytes()[0];
    if !(first.is_ascii_digit() || first == b'+' || first == b'-' || first == b'.') {
        return "!!str";
    }
    if first.is_ascii_digit() && YAML_TIMESTAMP.is_match(value) {
        return "!!timestamp";
    }
    let plain = value.replace('_', "");
    if parse_go_int(&plain).is_some() {
        return "!!int";
    }
    if YAML_FLOAT.is_match(&plain) && plain.parse::<f64>().is_ok() {
        return "!!float";
    }
    "!!str"
}

/// Go's strconv.ParseInt(s, 0, 64) (and ParseUint) plus yaml.v3's 0b/0o forms.
fn parse_go_int(s: &str) -> Option<i128> {
    let (negative, digits) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let (radix, body) = if let Some(rest) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        (16, rest)
    } else if let Some(rest) = digits.strip_prefix("0o").or_else(|| digits.strip_prefix("0O")) {
        (8, rest)
    } else if let Some(rest) = digits.strip_prefix("0b").or_else(|| digits.strip_prefix("0B")) {
        (2, rest)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (8, &digits[1..])
    } else {
        (10, digits)
    };
    if body.is_empty() || !body.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let magnitude = u64::from_str_radix(body, radix).ok()? as i128;
    let value = if negative { -magnitude } else { magnitude };
    if value < i64::MIN as i128 || (negative && value > i64::MAX as i128) {
        return None;
    }
    Some(value)
}

struct Events<'a> {
    parser: Parser<std::str::Chars<'a>>,
}

impl Events<'_> {
    fn next(&mut self) -> Result<Event, Error> {
        self.parser.next_token().map(|(event, _)| event).map_err(|e| Error::Yaml(e.to_string()))
    }
}

fn build(events: &mut Events<'_>, first: Event, depth: usize) -> Result<Node, Error> {
    if depth > MAX_BUILD_DEPTH {
        return Err(Error::Yaml("exceeded max depth".into()));
    }
    match first {
        Event::Scalar(value, style, anchor, tag) => {
            let resolved = match explicit_tag(&tag) {
                Some(tag) => tag,
                None if tag.is_some() || style != TScalarStyle::Plain => "!!str".to_string(),
                None => resolve_plain(&value).to_string(),
            };
            let scalar_tag = match resolved.as_str() {
                "!!str" => "!!str",
                "!!int" => "!!int",
                "!!bool" => "!!bool",
                "!!null" => "!!null",
                _ => "",
            };
            Ok(Node { kind: Kind::Scalar { value, tag: scalar_tag }, tag: resolved, anchored: anchor != 0 })
        }
        Event::SequenceStart(anchor, tag) => {
            let mut children = Vec::new();
            loop {
                match events.next()? {
                    Event::SequenceEnd => break,
                    event => children.push(build(events, event, depth + 1)?),
                }
            }
            let tag = explicit_tag(&tag).unwrap_or_else(|| "!!seq".into());
            Ok(Node { kind: Kind::Sequence(children), tag, anchored: anchor != 0 })
        }
        Event::MappingStart(anchor, tag) => {
            let mut children = Vec::new();
            loop {
                match events.next()? {
                    Event::MappingEnd => break,
                    event => children.push(build(events, event, depth + 1)?),
                }
            }
            let tag = explicit_tag(&tag).unwrap_or_else(|| "!!map".into());
            Ok(Node { kind: Kind::Mapping(children), tag, anchored: anchor != 0 })
        }
        Event::Alias(_) => Ok(Node { kind: Kind::Alias, tag: String::new(), anchored: false }),
        other => Err(Error::Yaml(format!("unexpected event {other:?}"))),
    }
}

/// Reads exactly one document; a second one is an error, as is an empty stream.
fn load(text: &str) -> Result<Node, Error> {
    let mut events = Events { parser: Parser::new_from_str(text) };
    match events.next()? {
        Event::StreamStart => {}
        other => return Err(Error::Yaml(format!("unexpected event {other:?}"))),
    }
    match events.next()? {
        Event::DocumentStart => {}
        _ => return Err(Error::Yaml("EOF".into())),
    }
    let first = events.next()?;
    let root = match first {
        Event::DocumentEnd => {
            Node { kind: Kind::Scalar { value: String::new(), tag: "!!null" }, tag: "!!null".into(), anchored: false }
        }
        event => {
            let root = build(&mut events, event, 1)?;
            match events.next()? {
                Event::DocumentEnd => {}
                other => return Err(Error::Yaml(format!("unexpected event {other:?}"))),
            }
            root
        }
    };
    match events.next() {
        Ok(Event::StreamEnd) => Ok(root),
        _ => Err(Error::Lyricsfile),
    }
}

/// Go's validateLyricsfileNode, the document node being depth 0.
fn validate(node: &Node, depth: usize) -> Result<(), Error> {
    if depth > 16 {
        return Err(Error::TooLarge);
    }
    if node.anchored || matches!(node.kind, Kind::Alias) {
        return Err(Error::Lyricsfile);
    }
    match &node.kind {
        Kind::Scalar { tag, .. } => {
            if tag.is_empty() {
                return Err(Error::Lyricsfile);
            }
            Ok(())
        }
        Kind::Mapping(children) => {
            if node.tag != "!!map" {
                return Err(Error::Lyricsfile);
            }
            if children.len() > 128 {
                return Err(Error::TooLarge);
            }
            let mut keys = HashSet::new();
            for key in children.iter().step_by(2) {
                match &key.kind {
                    Kind::Scalar { value, tag: "!!str" } if key.tag == "!!str" => {
                        if !keys.insert(value.as_str()) {
                            return Err(Error::Lyricsfile);
                        }
                    }
                    _ => return Err(Error::Lyricsfile),
                }
            }
            children.iter().try_for_each(|child| validate(child, depth + 1))
        }
        Kind::Sequence(children) => {
            if node.tag != "!!seq" {
                return Err(Error::Lyricsfile);
            }
            children.iter().try_for_each(|child| validate(child, depth + 1))
        }
        Kind::Alias => Err(Error::Lyricsfile),
    }
}

// Decoding into the document, as yaml.v3 decodes into lyricsfileDocument.

fn is_null(node: &Node) -> bool {
    matches!(node.kind, Kind::Scalar { tag: "!!null", .. })
}

fn type_error(node: &Node, into: &str) -> Error {
    Error::Yaml(format!("cannot unmarshal {} into {into}", node.tag))
}

fn decode_string(node: &Node) -> Result<String, Error> {
    match &node.kind {
        _ if is_null(node) => Ok(String::new()),
        Kind::Scalar { value, .. } => Ok(value.clone()),
        _ => Err(type_error(node, "string")),
    }
}

fn decode_int(node: &Node) -> Result<Option<i64>, Error> {
    match &node.kind {
        _ if is_null(node) => Ok(None),
        Kind::Scalar { value, tag: "!!int" } => parse_go_int(&value.replace('_', ""))
            .and_then(|v| i64::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| type_error(node, "int64")),
        _ => Err(type_error(node, "int64")),
    }
}

fn decode_bool(node: &Node) -> Result<bool, Error> {
    match &node.kind {
        _ if is_null(node) => Ok(false),
        Kind::Scalar { value, tag: "!!bool" } => Ok(matches!(value.as_str(), "true" | "True" | "TRUE")),
        _ => Err(type_error(node, "bool")),
    }
}

/// The key/value pairs of a mapping; null is an empty mapping.
fn decode_map(node: &Node) -> Result<Vec<(&str, &Node)>, Error> {
    match &node.kind {
        _ if is_null(node) => Ok(Vec::new()),
        Kind::Mapping(children) => Ok(children
            .chunks(2)
            .filter_map(|pair| match (&pair[0].kind, pair.get(1)) {
                (Kind::Scalar { value, .. }, Some(v)) => Some((value.as_str(), v)),
                _ => None,
            })
            .collect()),
        _ => Err(type_error(node, "struct")),
    }
}

fn decode_seq(node: &Node) -> Result<&[Node], Error> {
    match &node.kind {
        _ if is_null(node) => Ok(&[]),
        Kind::Sequence(children) => Ok(children),
        _ => Err(type_error(node, "slice")),
    }
}

#[derive(Default)]
struct Metadata {
    title: String,
    artist: String,
    album: String,
    duration_ms: i64,
    instrumental: bool,
}

#[derive(Default, Clone)]
struct Span {
    text: String,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
}

impl Span {
    fn timing(&self) -> Option<(Seconds, Seconds)> {
        let start = self.start_ms.filter(|s| *s >= 0)?;
        match self.end_ms {
            None => Some((milliseconds(start), 0.0)),
            Some(end) if end >= start => Some((milliseconds(start), milliseconds(end))),
            Some(_) => None,
        }
    }
}

struct DocLine {
    span: Span,
    words: Vec<Span>,
}

#[derive(Default)]
struct Document {
    version: String,
    metadata: Metadata,
    lines: Vec<DocLine>,
    plain: String,
}

fn decode_span(pairs: &[(&str, &Node)]) -> Result<Span, Error> {
    let mut span = Span::default();
    for (key, value) in pairs {
        match *key {
            "text" => span.text = decode_string(value)?,
            "start_ms" => span.start_ms = decode_int(value)?,
            "end_ms" => span.end_ms = decode_int(value)?,
            _ => {}
        }
    }
    Ok(span)
}

fn decode_document(root: &Node) -> Result<Document, Error> {
    let mut doc = Document::default();
    for (key, value) in decode_map(root)? {
        match key {
            "version" => doc.version = decode_string(value)?,
            "plain" => doc.plain = decode_string(value)?,
            "metadata" => {
                for (key, value) in decode_map(value)? {
                    match key {
                        "title" => doc.metadata.title = decode_string(value)?,
                        "artist" => doc.metadata.artist = decode_string(value)?,
                        "album" => doc.metadata.album = decode_string(value)?,
                        "duration_ms" => doc.metadata.duration_ms = decode_int(value)?.unwrap_or(0),
                        "instrumental" => doc.metadata.instrumental = decode_bool(value)?,
                        _ => {}
                    }
                }
            }
            "lines" => {
                for line in decode_seq(value)? {
                    let pairs = decode_map(line)?;
                    let span = decode_span(&pairs)?;
                    let mut words = Vec::new();
                    if let Some((_, value)) = pairs.iter().find(|(k, _)| *k == "words") {
                        for word in decode_seq(value)? {
                            words.push(decode_span(&decode_map(word)?)?);
                        }
                    }
                    doc.lines.push(DocLine { span, words });
                }
            }
            _ => {}
        }
    }
    Ok(doc)
}

/// Lyricsfile version 1.0 only.
pub fn parse_lyricsfile(data: &[u8]) -> Result<Lyrics, Error> {
    let text = decode(data)?;
    let root = load(text)?;
    if !matches!(root.kind, Kind::Mapping(_)) {
        return Err(Error::Lyricsfile);
    }
    // The document node wraps the root at depth 0.
    validate(&root, 1)?;
    let document = decode_document(&root)?;
    if document.version != "1.0" {
        return Err(Error::Lyricsfile);
    }
    let meta = &document.metadata;
    if meta.instrumental {
        return Ok(Lyrics {
            instrumental: true,
            title: meta.title.clone(),
            artist: meta.artist.clone(),
            album: meta.album.clone(),
            duration_ms: meta.duration_ms,
            source: SourceFormat::Lyricsfile,
            raw: Some(data.to_vec()),
            ..Default::default()
        });
    }
    if document.lines.len() > MAX_LINES || document.plain.matches('\n').count() + 1 > MAX_LINES {
        return Err(Error::TooLarge);
    }
    let mut result = Lyrics {
        plain: document.plain.clone(),
        title: meta.title.clone(),
        artist: meta.artist.clone(),
        album: meta.album.clone(),
        duration_ms: meta.duration_ms,
        source: SourceFormat::Lyricsfile,
        raw: Some(data.to_vec()),
        ..Default::default()
    };
    let mut word_count = 0;
    for source in &document.lines {
        let (start, end) = source.span.timing().ok_or(Error::Lyricsfile)?;
        word_count += source.words.len();
        if word_count > MAX_WORDS {
            return Err(Error::TooLarge);
        }
        let mut line = Line { start, end, text: source.span.text.clone(), ..Default::default() };
        let words = lyricsfile_words(&source.words);
        let words_text = join_words(&words);
        if line.text.is_empty() {
            line.text = words_text.clone();
        }
        if words_text == line.text && !words_text.trim().is_empty() {
            for word in &words {
                line.start = line.start.min(word.start);
            }
            line.words = words;
        }
        result.synced.push(line);
    }
    sort_lines(&mut result.synced);
    if result.plain.is_empty() {
        result.plain = result.synced.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    }
    Ok(result)
}

fn lyricsfile_words(source: &[Span]) -> Vec<Word> {
    let mut words = Vec::with_capacity(source.len());
    for span in source {
        let Some((start, end)) = span.timing() else { return Vec::new() };
        words.push(Word { start, end, text: span.text.clone() });
    }
    words
}

/// Seconds to whole milliseconds for YAML.
fn stamp_ms(seconds: Seconds) -> Result<i64, Error> {
    if !seconds.is_finite() || seconds < 0.0 || seconds > (i64::MAX / 1000) as f64 {
        return Err(Error::Lyricsfile);
    }
    Ok((seconds * 1000.0).round() as i64)
}

/// Converts words when they are complete, timed, and spell out the line text: the same
/// condition parse_lyricsfile uses to keep them.
fn lyricsfile_spans(words: &[Word], line_text: &str) -> Option<Vec<Span>> {
    if words.is_empty() {
        return None;
    }
    let joined = join_words(words);
    if joined != line_text || joined.trim().is_empty() {
        return None;
    }
    let mut spans = Vec::with_capacity(words.len());
    for word in words {
        let start = stamp_ms(word.start).ok()?;
        let mut span = Span { text: word.text.clone(), start_ms: Some(start), end_ms: None };
        if word.end != 0.0 {
            let end = stamp_ms(word.end).ok().filter(|end| *end >= start)?;
            span.end_ms = Some(end);
        }
        spans.push(span);
    }
    Some(spans)
}

/// A YAML scalar for `s`: plain when that reads back as the same string, double-quoted otherwise.
fn scalar(s: &str) -> String {
    let plain_ok = !s.is_empty()
        && resolve_plain(s) == "!!str"
        && !s.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c) || c.is_whitespace())
        && !s.ends_with(|c: char| c == ':' || c.is_whitespace())
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.chars().any(|c| c.is_control() || c == '\u{feff}' || c == '\u{2028}' || c == '\u{2029}' || c == '\u{85}');
    if plain_ok {
        s.to_string()
    } else {
        let mut quoted = serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
        quoted = quoted.replace('\u{2028}', "\\L").replace('\u{2029}', "\\P").replace('\u{85}', "\\N");
        quoted
    }
}

impl Lyrics {
    /// Encodes these lyrics as Lyricsfile 1.0, which needs `title` and `artist` and drops voices
    /// and groups. Lyrics parsed from a Lyricsfile come back byte for byte.
    pub fn as_lyricsfile(&self) -> Result<Vec<u8>, Error> {
        if self.source == SourceFormat::Lyricsfile
            && let Some(raw) = &self.raw
        {
            return Ok(raw.clone());
        }
        if self.title.is_empty() || self.artist.is_empty() || self.duration_ms < 0 {
            return Err(Error::Lyricsfile);
        }
        let mut out = String::from("version: \"1.0\"\nmetadata:\n");
        out += &format!("  title: {}\n  artist: {}\n", scalar(&self.title), scalar(&self.artist));
        if !self.album.is_empty() {
            out += &format!("  album: {}\n", scalar(&self.album));
        }
        if self.duration_ms != 0 {
            out += &format!("  duration_ms: {}\n", self.duration_ms);
        }
        if self.instrumental {
            out += "  instrumental: true\n";
            return Ok(out.into_bytes());
        }
        if self.synced.len() > MAX_LINES {
            return Err(Error::TooLarge);
        }
        let mut word_count = 0;
        for line in &self.synced {
            word_count += line.words.len();
            if word_count > MAX_WORDS {
                return Err(Error::TooLarge);
            }
        }
        let mut lines = self.synced.clone();
        sort_lines(&mut lines);
        let mut body = String::new();
        let mut texts = Vec::with_capacity(lines.len());
        for line in &lines {
            let mut start = stamp_ms(line.start)?;
            let text = if line.text.is_empty() { join_words(&line.words) } else { line.text.clone() };
            let mut end_ms = None;
            if line.end != 0.0 {
                let end = stamp_ms(line.end)?;
                if end < start {
                    return Err(Error::Lyricsfile);
                }
                end_ms = Some(end);
            }
            let spans = lyricsfile_spans(&line.words, &text);
            if let Some(spans) = &spans {
                for span in spans {
                    start = start.min(span.start_ms.unwrap_or(start));
                }
            }
            body += &format!("  - text: {}\n    start_ms: {start}\n", scalar(&text));
            if let Some(end) = end_ms {
                body += &format!("    end_ms: {end}\n");
            }
            if let Some(spans) = spans {
                body += "    words:\n";
                for span in spans {
                    body += &format!(
                        "      - text: {}\n        start_ms: {}\n",
                        scalar(&span.text),
                        span.start_ms.unwrap_or(0)
                    );
                    if let Some(end) = span.end_ms {
                        body += &format!("        end_ms: {end}\n");
                    }
                }
            }
            texts.push(text);
        }
        let plain = if self.plain.is_empty() { texts.join("\n") } else { self.plain.clone() };
        if plain.matches('\n').count() + 1 > MAX_LINES {
            return Err(Error::TooLarge);
        }
        if !lines.is_empty() {
            out += "lines:\n";
            out += &body;
        }
        if !plain.is_empty() {
            out += &format!("plain: {}\n", scalar(&plain));
        }
        Ok(out.into_bytes())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cache::{CACHE_VERSION, CacheEntry, cache_key};
    use crate::client::tests::{deny_network, isolate, stub, write_entry};
    use crate::lrc::parse_lrc;
    use crate::lrc::tests::{assert_lines, line, nearly, wline, word};
    use crate::lrclib::{LrclibRecord, decode_lrclib};
    use crate::types::{Provider, Request};
    use std::sync::Arc;

    pub(crate) const WORD_LYRICSFILE: &str = r#"version: "1.0"
metadata:
  title: Fixture
  artist: Fixture
lines:
  - text: Hello world
    start_ms: 1200
    end_ms: 2800
    words:
      - text: "Hello "
        start_ms: 1200
        end_ms: 1900
      - text: world
        start_ms: 1900
        end_ms: 2800
plain: |
  Hello world

  Another verse
"#;

    fn now() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
    }

    #[tokio::test]
    async fn lookup_preserves_words_through_cache() {
        let client = isolate();
        let payload = LrclibRecord {
            lyricsfile: WORD_LYRICSFILE.into(),
            synced_lyrics: "[00:01.20]Legacy line".into(),
            ..Default::default()
        };
        stub(
            &client,
            Arc::new(move |_, _| {
                let payload = payload.clone();
                Box::pin(async move { decode_lrclib(payload) })
            }),
        );
        let mut req = Request {
            artist: "Fixture".into(),
            title: "Fixture".into(),
            providers: Some(vec![Provider::LRCLIB]),
            ..Default::default()
        };
        write_entry(
            &client,
            &cache_key(&req),
            &CacheEntry {
                version: CACHE_VERSION - 1,
                fetched: now(),
                lyrics: Lyrics { plain: "old line-only result".into(), ..Default::default() },
                ..Default::default()
            },
        );
        for i in 0..2 {
            let result = client.lookup(&req).await.unwrap();
            assert!(
                result.found
                    && result.cached == (i == 1)
                    && result.source == "lrclib"
                    && result.plain == "Hello world\n\nAnother verse\n",
                "lookup {i}: {result:?}"
            );
            assert_lines(
                &result.synced,
                &[wline(1.2, "Hello world", vec![word(1.2, 1.9, "Hello "), word(1.9, 2.8, "world")])],
            );
            deny_network(&client);
            req.cache_only = true;
        }
    }

    #[test]
    fn fallback_to_lrc() {
        for document in [
            "[broken yaml".to_string(),
            WORD_LYRICSFILE.replacen(r#"version: "1.0""#, r#"version: "2.0""#, 1),
            format!("{WORD_LYRICSFILE}\n---\nversion: '1.0'\n"),
            format!("{WORD_LYRICSFILE}\nplain: duplicate\n"),
            format!("{WORD_LYRICSFILE}\nextra: &alias [*alias]\n"),
            format!("{WORD_LYRICSFILE}\nextra: !custom value\n"),
            WORD_LYRICSFILE.replacen("start_ms: 1200", "start_ms: -1", 1),
            WORD_LYRICSFILE.replacen("start_ms: 1200", "start_ms: 1.5", 1),
            WORD_LYRICSFILE.replacen("start_ms: 1200", "missing_start: 1200", 1),
            WORD_LYRICSFILE.replacen("end_ms: 2800", "end_ms: 100", 1),
        ] {
            assert!(parse_lyricsfile(document.as_bytes()).is_err(), "accepted {document:?}");
            let payload = LrclibRecord {
                lyricsfile: document,
                synced_lyrics: "[00:02]Still readable".into(),
                ..Default::default()
            };
            let result = decode_lrclib(payload).unwrap();
            assert_lines(&result.synced, &[line(2.0, "Still readable")]);
        }
    }

    #[test]
    fn plain_and_instrumental() {
        for document in [
            "version: '1.0'\nmetadata: {}\nplain: |\n  First\n\n  Last\n",
            "version: '1.0'\nmetadata: {instrumental: true}\n",
        ] {
            let result = decode_lrclib(LrclibRecord { lyricsfile: document.into(), ..Default::default() }).unwrap();
            assert!(!result.is_empty() && result.synced.is_empty(), "Lyricsfile-only response: {result:?}");
            if !result.instrumental {
                assert_eq!(result.plain, "First\n\nLast\n");
            }
        }
    }

    #[tokio::test]
    async fn sidecar_and_fallback() {
        let client = isolate();
        deny_network(&client);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.lyricsfile.yaml");
        std::fs::write(&path, WORD_LYRICSFILE).unwrap();
        std::fs::write(dir.path().join("track.lrc"), "[00:02]LRC fallback").unwrap();
        let req =
            Request { file_url: format!("file://{}", dir.path().join("track.flac").display()), ..Default::default() };
        let result = client.lookup(&req).await.unwrap();
        assert!(
            result.source == "sidecar" && result.synced.len() == 1 && result.synced[0].words.len() == 2,
            "word sidecar: {result:?}"
        );
        std::fs::write(&path, "invalid: [").unwrap();
        let result = client.lookup(&req).await.unwrap();
        assert_lines(&result.synced, &[line(2.0, "LRC fallback")]);
    }

    #[test]
    fn incomplete_words_preserve_line() {
        for document in [
            WORD_LYRICSFILE.replacen("text: world", "missing_text: world", 1),
            WORD_LYRICSFILE.replacen("text: world", "text: there", 1),
            WORD_LYRICSFILE.replacen("start_ms: 1900", "start_ms: -1", 1),
            WORD_LYRICSFILE.replacen("start_ms: 1900", "missing_start: 1900", 1),
        ] {
            let result = parse_lyricsfile(document.as_bytes()).unwrap();
            assert_lines(&result.synced, &[line(1.2, "Hello world")]);
        }
    }

    #[test]
    fn limits() {
        let mut fields = String::new();
        for i in 0..65 {
            fields += &format!("field{i}: value\n");
        }
        for document in [
            fields,
            format!("version: '1.0'\nlines:\n{}", "- {text: x, start_ms: 0}\n".repeat(MAX_LINES + 1)),
            format!(
                "version: '1.0'\nlines:\n- text: x\n  start_ms: 0\n  words:\n{}",
                "  - {text: x, start_ms: 0}\n".repeat(MAX_WORDS + 1)
            ),
            format!("version: '1.0'\nplain: |\n{}", "  line\n".repeat(MAX_LINES + 1)),
            format!("version: '1.0'\nextra: {}{}", "[".repeat(20), "]".repeat(20)),
        ] {
            assert_eq!(
                parse_lyricsfile(document.as_bytes()).unwrap_err(),
                Error::TooLarge,
                "{:?}",
                &document[..document.len().min(60)]
            );
        }
    }

    #[test]
    fn round_trip() {
        let source = Lyrics {
            title: "Fixture".into(),
            artist: "Fixture".into(),
            album: "Fixture".into(),
            duration_ms: 30000,
            synced: vec![Line {
                start: 1.2,
                end: 2.8,
                text: "Hello world".into(),
                words: vec![word(1.2, 1.9, "Hello "), word(1.9, 2.8, "world")],
                ..Default::default()
            }],
            plain: "Hello world".into(),
            ..Default::default()
        };
        let out = source.as_lyricsfile().unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        for want in [
            "title: Fixture",
            "artist: Fixture",
            "album: Fixture",
            "duration_ms: 30000",
            "start_ms: 1200",
            "end_ms: 2800",
            "words:",
        ] {
            assert!(text.contains(want), "output missing {want:?}:\n{text}");
        }
        let mut again = parse_lyricsfile(&out).unwrap();
        assert_lines(&again.synced, &source.synced);
        assert!(again.synced.len() == 1 && nearly(again.synced[0].end, source.synced[0].end));
        assert!(
            again.title == source.title
                && again.artist == source.artist
                && again.album == source.album
                && again.duration_ms == source.duration_ms
                && again.plain == source.plain
        );
        again.source = SourceFormat::Unknown;
        again.raw = None;
        let second = again.as_lyricsfile().unwrap();
        assert_eq!(String::from_utf8(second).unwrap(), text);
    }

    #[test]
    fn sorts_output() {
        let source = Lyrics {
            title: "T".into(),
            artist: "A".into(),
            synced: vec![line(20.0, "Second"), line(10.0, "First")],
            plain: "First\nSecond".into(),
            ..Default::default()
        };
        let out = String::from_utf8(source.as_lyricsfile().unwrap()).unwrap();
        assert!(out.find("Second").unwrap() > out.find("First").unwrap(), "lines are not sorted by start:\n{out}");
        let back = parse_lyricsfile(out.as_bytes()).unwrap();
        assert_lines(&back.synced, &[line(10.0, "First"), line(20.0, "Second")]);
    }

    #[test]
    fn returns_source_verbatim() {
        let parsed = parse_lyricsfile(WORD_LYRICSFILE.as_bytes()).unwrap();
        assert!(parsed.source == SourceFormat::Lyricsfile && parsed.title == "Fixture" && parsed.artist == "Fixture");
        assert_eq!(parsed.as_lyricsfile().unwrap(), WORD_LYRICSFILE.as_bytes());
    }

    #[test]
    fn from_any_source() {
        for (name, source) in [
            ("line-synced lrc", "[00:01.20]Hello world\n[00:03.00]Second line"),
            ("word-synced lrc", "[00:01.20]<00:01.20>Hel<00:01.50>lo world"),
            ("plain-only lrc", "no timestamps here\njust text"),
        ] {
            let mut source = parse_lrc(source.as_bytes()).unwrap();
            source.title = "T".into();
            source.artist = "A".into();
            let marshaled = source.as_lyricsfile().unwrap();
            let back = parse_lyricsfile(&marshaled)
                .unwrap_or_else(|e| panic!("{name}: {e}\n{}", String::from_utf8_lossy(&marshaled)));
            assert_lines(&back.synced, &source.synced);
            assert_eq!(back.plain, source.plain, "{name}");
        }
    }

    #[test]
    fn instrumental_and_empty() {
        let instrumental = Lyrics { instrumental: true, title: "T".into(), artist: "A".into(), ..Default::default() }
            .as_lyricsfile()
            .unwrap();
        let text = String::from_utf8(instrumental.clone()).unwrap();
        for unwanted in ["lines", "plain"] {
            assert!(!text.contains(unwanted), "instrumental document contains {unwanted:?}:\n{text}");
        }
        assert!(parse_lyricsfile(&instrumental).unwrap().instrumental);
        let empty = Lyrics { title: "T".into(), artist: "A".into(), ..Default::default() }.as_lyricsfile().unwrap();
        assert!(parse_lyricsfile(&empty).unwrap().is_empty());
    }

    #[test]
    fn drops_broken_words() {
        for l in [
            Line {
                start: 1.0,
                end: 2.0,
                text: "Hello world".into(),
                words: vec![word(1.0, 0.0, "Hello "), word(1.5, 0.0, "there")],
                ..Default::default()
            },
            Line {
                start: 1.0,
                end: 2.0,
                text: "Hello world".into(),
                words: vec![word(1.0, 0.0, "Hello "), word(-1.0, 0.0, "world")],
                ..Default::default()
            },
        ] {
            let out = Lyrics {
                title: "T".into(),
                artist: "A".into(),
                synced: vec![l],
                plain: "Hello world".into(),
                ..Default::default()
            }
            .as_lyricsfile()
            .unwrap();
            let back = parse_lyricsfile(&out).unwrap();
            assert_lines(
                &back.synced,
                &[Line { start: 1.0, end: 2.0, text: "Hello world".into(), ..Default::default() }],
            );
        }
    }

    #[test]
    fn invalid() {
        assert_eq!(Lyrics::default().as_lyricsfile().unwrap_err(), Error::Lyricsfile);
        assert_eq!(
            Lyrics { title: "T".into(), artist: "A".into(), duration_ms: -1, ..Default::default() }
                .as_lyricsfile()
                .unwrap_err(),
            Error::Lyricsfile
        );
        for l in [
            line(-1.0, "x"),
            Line { start: 2.0, end: 1.0, text: "x".into(), ..Default::default() },
            line(f64::INFINITY, "x"),
        ] {
            assert_eq!(
                Lyrics { title: "T".into(), artist: "A".into(), synced: vec![l], ..Default::default() }
                    .as_lyricsfile()
                    .unwrap_err(),
                Error::Lyricsfile
            );
        }
        let too_many = vec![Line::default(); MAX_LINES + 1];
        assert_eq!(
            Lyrics { title: "T".into(), artist: "A".into(), synced: too_many.clone(), ..Default::default() }
                .as_lyricsfile()
                .unwrap_err(),
            Error::TooLarge
        );
        assert_eq!(
            Lyrics {
                title: "T".into(),
                artist: "A".into(),
                synced: too_many,
                plain: "short".into(),
                ..Default::default()
            }
            .as_lyricsfile()
            .unwrap_err(),
            Error::TooLarge
        );
        let one = Line {
            start: 1.0,
            text: "x".repeat(MAX_WORDS + 1),
            words: vec![Word::default(); MAX_WORDS + 1],
            ..Default::default()
        };
        assert_eq!(
            Lyrics { title: "T".into(), artist: "A".into(), synced: vec![one], ..Default::default() }
                .as_lyricsfile()
                .unwrap_err(),
            Error::TooLarge
        );
        assert_eq!(
            Lyrics {
                title: "T".into(),
                artist: "A".into(),
                plain: "line\n".repeat(MAX_LINES + 1),
                ..Default::default()
            }
            .as_lyricsfile()
            .unwrap_err(),
            Error::TooLarge
        );
    }

    #[test]
    fn scalars_round_trip() {
        for s in [
            "Hello",
            "true",
            "1.0",
            "123",
            "null",
            "",
            "a: b",
            "- x",
            "#tag",
            "it's",
            "say \"hi\"",
            "line\nbreak",
            " lead",
            "trail ",
            "~",
            "0x10",
            "2024-01-02",
            "日本語",
            "x #y",
            "ok:",
        ] {
            let doc = format!("version: \"1.0\"\nmetadata:\n  title: {}\n  artist: a\n", scalar(s));
            let parsed = parse_lyricsfile(doc.as_bytes()).unwrap_or_else(|e| panic!("{s:?}: {e}\n{doc}"));
            assert_eq!(parsed.title, s, "{doc}");
        }
    }
}
