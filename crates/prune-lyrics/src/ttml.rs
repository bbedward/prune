//! TTML with `ttm:agent` voices and the `x-bg` role for backing vocals. Ported from `ttml.go`.

use std::collections::BTreeMap;

use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use crate::error::Error;
use crate::lrc::{MAX_LINES, MAX_WORDS, decode};
use crate::types::{
    Line, Lyrics, Seconds, SourceFormat, Voice, VoiceId, Word, bounded_voice_id, sort_lines, to_ms, trim_words,
    voice_metadata,
};

const TTML_MAX_DEPTH: usize = 32;

/// What an element hands down to its children.
#[derive(Clone, Default)]
struct Scope {
    start: Seconds,
    end: Seconds,
    timed: bool,
    word_timed: bool,
    skipped: bool,
    background: bool,
    agent_name: bool,
    voice: VoiceId,
}

/// One voice within a `<p>`. A lead and its x-bg backing vocal are two.
struct TtmlLine {
    start: Seconds,
    end: Seconds,
    voice: VoiceId,
    background: bool,
    word_timed: bool,
    words: Vec<TtmlWord>,
}

struct TtmlWord {
    start: Seconds,
    end: Seconds,
    text: String,
}

#[derive(Default)]
struct Parser {
    scopes: Vec<Scope>,
    root_seen: bool,
    in_body: bool,
    length: Seconds,
    in_paragraph: bool,
    parts: Vec<TtmlLine>,
    paragraphs: usize,
    words: usize,

    agent: VoiceId,
    agent_name: String,

    plain: Vec<String>,
    synced: Vec<Line>,
    voices: BTreeMap<VoiceId, Voice>,
}

/// Parses TTML, understanding `ttm:agent` voices and the `x-bg` role for backing vocals.
pub fn parse_ttml(data: &[u8]) -> Result<Lyrics, Error> {
    let text = decode(data)?;
    let mut reader = Reader::from_str(text);
    {
        let config = reader.config_mut();
        config.trim_text(false);
        config.check_end_names = true;
        config.expand_empty_elements = false;
    }
    let mut parser = Parser::default();
    loop {
        let event = reader.read_event().map_err(|e| Error::Xml(e.to_string()))?;
        match event {
            Event::Eof => break,
            Event::Start(e) => parser.open(&e)?,
            Event::Empty(e) => {
                parser.open(&e)?;
                let name = local_name(&e);
                parser.close(&name)?;
            }
            Event::End(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                parser.close(&name)?;
            }
            Event::Text(e) => {
                let text = e.unescape().map_err(|e| Error::Xml(e.to_string()))?;
                parser.text(&text)?;
            }
            Event::CData(e) => {
                let text = String::from_utf8_lossy(&e.into_inner()).into_owned();
                parser.text(&text)?;
            }
            Event::DocType(_) => return Err(Error::Ttml),
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
        }
    }
    if !parser.root_seen {
        return Err(Error::Ttml);
    }
    if !parser.scopes.is_empty() {
        return Err(Error::Xml("unexpected EOF".into()));
    }

    sort_lines(&mut parser.synced);
    Ok(Lyrics {
        synced: parser.synced,
        plain: parser.plain.join("\n"),
        duration_ms: to_ms(parser.length),
        source: SourceFormat::Ttml,
        voices: parser.voices,
        ..Default::default()
    })
}

fn local_name(e: &BytesStart<'_>) -> String {
    String::from_utf8_lossy(e.local_name().as_ref()).into_owned()
}

impl Parser {
    fn open(&mut self, element: &BytesStart<'_>) -> Result<(), Error> {
        if self.scopes.len() >= TTML_MAX_DEPTH {
            return Err(Error::TooLarge);
        }
        let name = local_name(element);
        let mut scope = match self.scopes.last() {
            Some(parent) => parent.clone(),
            None if self.root_seen || name != "tt" => return Err(Error::Ttml),
            None => Scope::default(),
        };
        self.root_seen = true;

        let mut id = VoiceId::new();
        let mut kind = String::new();
        let mut duration: Seconds = 0.0;
        for attr in element.attributes().with_checks(false) {
            let attr = attr.map_err(|e| Error::Xml(e.to_string()))?;
            let key = String::from_utf8_lossy(attr.key.local_name().as_ref()).into_owned();
            let value = attr.unescape_value().map_err(|e| Error::Xml(e.to_string()))?;
            match key.as_str() {
                "begin" | "end" | "dur" => {
                    let at = ttml_seconds(&value)?;
                    match key.as_str() {
                        "begin" => {
                            scope.start = at;
                            scope.timed = true;
                            scope.word_timed = name == "span";
                        }
                        "end" => scope.end = at,
                        _ => duration = at,
                    }
                }
                "role" => match value.as_ref() {
                    "x-translation" | "x-transliteration" => scope.skipped = true,
                    "x-bg" => scope.background = true,
                    _ => {}
                },
                "agent" => scope.voice = bounded_voice_id(&value),
                "id" => id = bounded_voice_id(&value),
                "type" => kind = value.into_owned(),
                _ => {}
            }
        }
        if duration > 0.0 {
            scope.end = scope.start + duration;
        }
        if !scope.end.is_finite() {
            return Err(Error::Ttml);
        }
        if !self.in_body {
            if name == "agent" && !id.is_empty() {
                if self.voices.len() >= MAX_LINES {
                    return Err(Error::TooLarge);
                }
                self.agent = id.clone();
                self.voices.insert(id, voice_metadata("", &kind));
            } else if name == "name"
                && !self.agent.is_empty()
                && (kind == "full" || self.voices.get(&self.agent).is_none_or(|v| v.name.is_empty()))
            {
                scope.agent_name = true;
                self.agent_name.clear();
            }
        }

        let skipped = scope.skipped;
        let end = scope.end;
        self.scopes.push(scope);
        if name == "body" {
            self.in_body = true;
            self.length = end;
        }
        if !self.in_body || skipped {
            return Ok(());
        }
        match name.as_str() {
            "p" => {
                if self.in_paragraph {
                    return Err(Error::Ttml);
                }
                if self.paragraphs >= MAX_LINES {
                    return Err(Error::TooLarge);
                }
                self.paragraphs += 1;
                self.in_paragraph = true;
            }
            "br" => return self.text("\n"),
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), Error> {
        if text.is_empty() {
            return Ok(());
        }
        let Some(scope) = self.scopes.last().cloned() else { return Ok(()) };
        if scope.agent_name {
            self.agent_name.push_str(text);
        }
        if !self.in_paragraph || scope.skipped {
            return Ok(());
        }
        let text: String = if text != "\n" {
            text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect()
        } else {
            text.to_string()
        };
        let blank = text.trim().is_empty();

        let index = match self.parts.iter().position(|l| l.voice == scope.voice && l.background == scope.background) {
            Some(index) => index,
            None => {
                if blank {
                    return Ok(());
                }
                if self.parts.len() >= MAX_LINES {
                    return Err(Error::TooLarge);
                }
                self.parts.push(TtmlLine {
                    start: -1.0,
                    end: 0.0,
                    voice: scope.voice.clone(),
                    background: scope.background,
                    word_timed: false,
                    words: Vec::new(),
                });
                self.parts.len() - 1
            }
        };
        let line = &mut self.parts[index];
        line.word_timed = line.word_timed || scope.word_timed;

        let at = if scope.timed { scope.start } else { -1.0 };
        if scope.timed && !blank {
            if line.start < 0.0 || at < line.start {
                line.start = at;
            }
            if scope.end > at {
                line.end = line.end.max(scope.end);
            }
        }

        if let Some(last) = line.words.last_mut()
            && (!scope.word_timed || last.start == at)
        {
            last.text.push_str(&text);
            return Ok(());
        }
        self.words += 1;
        if self.words > MAX_WORDS {
            return Err(Error::TooLarge);
        }
        line.words.push(TtmlWord { start: at, end: scope.end, text });
        Ok(())
    }

    fn close(&mut self, name: &str) -> Result<(), Error> {
        let Some(scope) = self.scopes.pop() else { return Err(Error::Ttml) };
        match name {
            "name" => {
                if scope.agent_name && !self.agent.is_empty() {
                    let kind = match self.voices.get(&self.agent).and_then(|v| v.kind) {
                        Some(crate::types::VoiceType::Person) => "person",
                        Some(crate::types::VoiceType::Group) => "group",
                        None => "",
                    };
                    let voice = voice_metadata(self.agent_name.trim(), kind);
                    self.voices.insert(self.agent.clone(), voice);
                }
            }
            "agent" => self.agent.clear(),
            "body" => self.in_body = false,
            "p" if self.in_paragraph && !scope.skipped => return self.close_paragraph(),
            _ => {}
        }
        Ok(())
    }

    fn close_paragraph(&mut self) -> Result<(), Error> {
        let parts = std::mem::take(&mut self.parts);
        let count = parts.len();
        for part in parts {
            let mut line = part.finish();
            if line.text.is_empty() {
                continue;
            }
            self.plain.push(line.text.clone());
            if self.plain.len() > MAX_LINES {
                return Err(Error::TooLarge);
            }
            if count > 1 {
                line.group = self.paragraphs as i32;
            }
            if line.start >= 0.0 {
                self.synced.push(line);
            }
        }
        self.in_paragraph = false;
        Ok(())
    }
}

impl TtmlLine {
    fn finish(self) -> Line {
        let mut line = Line {
            start: self.start,
            end: self.end,
            voice: self.voice,
            background: self.background,
            ..Default::default()
        };
        let mut words = Vec::with_capacity(self.words.len());
        for source in self.words {
            let start = source.start.max(self.start);
            let end = if source.end > start { source.end } else { 0.0 };
            words.push(Word { start, end, text: source.text });
        }
        let words = trim_words(words);
        line.text = crate::types::join_words(&words);
        if self.word_timed {
            line.words = words;
        }
        line
    }
}

/// A TTML time: clock (`01:02.500`) or offset (`1250ms`, `1.5s`, `2m`, `1h`) form.
pub(crate) fn ttml_seconds(value: &str) -> Result<Seconds, Error> {
    let mut value = value;
    let mut scale = 1.0;
    for (suffix, unit) in [("ms", 0.001), ("s", 1.0), ("m", 60.0), ("h", 3600.0)] {
        if let Some(rest) = value.strip_suffix(suffix) {
            value = rest;
            scale = unit;
            break;
        }
    }
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() > 3 {
        return Err(Error::Ttml);
    }
    let mut seconds = 0.0;
    for part in parts {
        let number = crate::lrc::parse_float(part).ok_or(Error::Ttml)?;
        if number.is_nan() || number.is_infinite() || number < 0.0 {
            return Err(Error::Ttml);
        }
        seconds = seconds * 60.0 + number;
    }
    seconds *= scale;
    if seconds.is_infinite() {
        return Err(Error::Ttml);
    }
    Ok(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{isolate, stub};
    use crate::types::{Provider, Request, VoiceType};
    use std::sync::Arc;

    fn w(start: Seconds, end: Seconds, text: &str) -> Word {
        Word { start, end, text: text.into() }
    }

    #[tokio::test]
    async fn voices_and_backing_survive_cache() {
        let client = isolate();
        let document = r#"<tt xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata>
<ttm:agent xml:id="a" type="person"><ttm:name type="full">First singer</ttm:name></ttm:agent>
<ttm:agent xml:id="b" type="person"><ttm:name type="full">Second singer</ttm:name></ttm:agent>
</metadata></head><body><div>
<p begin="1" end="5" ttm:agent="a"><span begin="1" end="4">Lead</span><span ttm:role="x-bg"><span begin="2" end="5">Echo</span></span></p>
<p begin="3" end="6" ttm:agent="b"><span begin="3" end="6">Reply</span><span ttm:role="x-translation">Ignored translation</span></p>
</div></body></tt>"#;
        stub(&client, Arc::new(move |_, _| Box::pin(async move { parse_ttml(document.as_bytes()) })));
        let req = Request {
            title: "Track".into(),
            artist: "Artist".into(),
            providers: Some(vec![Provider::BETTER_LYRICS]),
            ..Default::default()
        };
        let want = vec![
            Line {
                start: 1.0,
                end: 4.0,
                text: "Lead".into(),
                voice: "a".into(),
                group: 1,
                words: vec![w(1.0, 4.0, "Lead")],
                ..Default::default()
            },
            Line {
                start: 2.0,
                end: 5.0,
                text: "Echo".into(),
                voice: "a".into(),
                background: true,
                group: 1,
                words: vec![w(2.0, 5.0, "Echo")],
            },
            Line {
                start: 3.0,
                end: 6.0,
                text: "Reply".into(),
                voice: "b".into(),
                words: vec![w(3.0, 6.0, "Reply")],
                ..Default::default()
            },
        ];
        for cached in [false, true] {
            let result = client.lookup(&req).await.unwrap();
            assert_eq!(result.cached, cached);
            assert_eq!(result.synced, want);
            assert_eq!(result.voices["a"].name, "First singer");
            assert_eq!(result.voices["b"].kind, Some(VoiceType::Person));
        }
    }

    #[test]
    fn word_timing() {
        let result = parse_ttml(br#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div begin="1.200"><p begin="1.200" end="3.0"><span end="1.600" begin="1.200">Hello</span> <span dur="1s" begin="1.750"><span>world</span></span><br/>again &amp; again</p></div></body></tt>"#).unwrap();
        assert_eq!(result.synced.len(), 1);
        assert_eq!(result.synced[0].start, 1.2);
        assert_eq!(result.synced[0].text, "Hello world\nagain & again");
        assert_eq!(result.synced[0].words, vec![w(1.2, 1.6, "Hello "), w(1.75, 2.75, "world\nagain & again")]);
    }

    #[test]
    fn line_and_plain_lyrics() {
        for (name, body, time, synced) in [
            ("clock", r#"<p begin="01:02.500">Plain line</p>"#, 62.5, true),
            ("milliseconds", r#"<p begin="1250ms">Plain line</p>"#, 1.25, true),
            ("untimed", r#"<p>Plain line</p>"#, 0.0, false),
        ] {
            let result = parse_ttml(format!("<tt><body><div>{body}</div></body></tt>").as_bytes()).unwrap();
            assert_eq!(result.plain, "Plain line", "{name}");
            assert_eq!(!result.synced.is_empty(), synced, "{name}");
            if synced {
                assert_eq!(result.synced[0].start, time, "{name}");
                assert!(result.synced[0].words.is_empty(), "{name}");
            }
        }
    }

    #[test]
    fn indented_words_and_fragmented_text() {
        let result = parse_ttml(b"<tt><body><p>\n <span begin=\"6\">word</span>\n</p></body></tt>").unwrap();
        assert_eq!(
            result.synced[0],
            Line { start: 6.0, text: "word".into(), words: vec![w(6.0, 0.0, "word")], ..Default::default() }
        );
        let doc = format!("<tt><body><p begin=\"1\">{}</p></body></tt>", "a<!-- split -->".repeat(20000));
        let result = parse_ttml(doc.as_bytes()).unwrap();
        assert_eq!(result.plain.len(), 20000);
    }

    #[test]
    fn rejects_invalid_and_excessive_input() {
        for text in [
            r#"<tt><body><p begin="NaN">bad</p></body></tt>"#.to_string(),
            r#"<tt><body><p begin="-1">bad</p></body></tt>"#.to_string(),
            r#"<tt><body><p begin="1:2:3:4">bad</p></body></tt>"#.to_string(),
            r#"<tt><body><p><span begin="1e308" dur="1e308">bad</span></p></body></tt>"#.to_string(),
            r#"<!DOCTYPE tt [<!ENTITY text "bad">]><tt><body><p>&text;</p></body></tt>"#.to_string(),
            r#"<tt><body><p>unclosed</body></tt>"#.to_string(),
            r#"<tt/><tt/>"#.to_string(),
            format!("<tt>{}{}</tt>", "<div>".repeat(33), "</div>".repeat(33)),
            format!("<tt><body>{}</body></tt>", "<p>line</p>".repeat(MAX_LINES + 1)),
        ] {
            assert!(parse_ttml(text.as_bytes()).is_err(), "invalid TTML accepted ({} bytes)", text.len());
        }
    }

    #[test]
    fn oversized_voice_falls_back_to_unlabelled_lyrics() {
        let id = "a".repeat(200000);
        let result = parse_ttml(
            format!(
                r#"<tt><body agent="{id}"><p begin="1" end="2">Text</p><p begin="2" end="3">More text</p></body></tt>"#
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(result.synced.len(), 2);
        assert!(result.synced[0].voice.is_empty() && result.synced[1].voice.is_empty());
    }

    #[tokio::test]
    async fn ttml_sidecar() {
        let client = isolate();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("track.ttml"), r#"<tt><body><p begin="2">From TTML</p></body></tt>"#).unwrap();
        let req =
            Request { file_url: format!("file://{}", dir.path().join("track.flac").display()), ..Default::default() };
        let result = client.lookup(&req).await.unwrap();
        assert_eq!(result.source, Provider::SIDECAR);
        assert_eq!(result.synced.len(), 1);
        assert_eq!(result.synced[0].text, "From TTML");
    }
}
