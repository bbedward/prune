//! LyricsPlus: JSON with syllable timing, singers and backing vocals. Ported from `lyricsplus.go`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use crate::error::Error;
use crate::lrc::{MAX_LINES, MAX_WORDS};
use crate::providers::{Http, nullable};
use crate::ttml::ttml_seconds;
use crate::types::{
    Line, Lyrics, Request, Voice, VoiceId, Word, bounded_voice_id, join_words, milliseconds, sort_lines, to_ms,
    trim_words, voice_metadata,
};

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusAgent {
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(default, deserialize_with = "nullable")]
    pub alias: String,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusMetadata {
    #[serde(default, deserialize_with = "nullable")]
    pub agents: BTreeMap<String, LyricsPlusAgent>,
    #[serde(rename = "totalDuration", default, deserialize_with = "nullable")]
    pub total_duration: String,
    #[serde(default, deserialize_with = "nullable")]
    pub artist: String,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusProcessing {
    #[serde(rename = "selectedSongMetadata", default, deserialize_with = "nullable")]
    pub selected: LyricsPlusMetadata,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusResponse {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(default, deserialize_with = "nullable")]
    pub lyrics: Vec<LyricsPlusLine>,
    #[serde(default, deserialize_with = "nullable")]
    pub metadata: LyricsPlusMetadata,
    #[serde(rename = "processingTime", default, deserialize_with = "nullable")]
    pub processing: LyricsPlusProcessing,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusElement {
    #[serde(default, deserialize_with = "nullable")]
    pub singer: String,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusLine {
    #[serde(default)]
    pub time: Option<i64>,
    #[serde(default, deserialize_with = "nullable")]
    pub duration: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(rename = "syllabus", default, deserialize_with = "nullable")]
    pub words: Vec<LyricsPlusWord>,
    #[serde(default, deserialize_with = "nullable")]
    pub element: LyricsPlusElement,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct LyricsPlusWord {
    #[serde(default)]
    pub time: Option<i64>,
    #[serde(default, deserialize_with = "nullable")]
    pub duration: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(rename = "isBackground", default, deserialize_with = "nullable")]
    pub background: bool,
}

pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let query = req.query("title", "artist", "album", "duration");
    let payload: LyricsPlusResponse =
        http.get_json("https://lyricsplus.binimum.org/v2/lyrics/get", &query, Duration::from_secs(4)).await?;
    lyrics_plus_for(req, payload)
}

/// It answers a tribute band with the original's lyrics: the words are right, the timing isn't.
fn lyrics_plus_for(req: &Request, payload: LyricsPlusResponse) -> Result<Lyrics, Error> {
    let original = [&payload.processing.selected, &payload.metadata].iter().any(|song| req.covers(&song.artist));
    let mut lyrics = decode_lyrics_plus(payload)?;
    if original {
        lyrics.synced.clear();
    }
    Ok(lyrics)
}

pub(crate) fn decode_lyrics_plus(payload: LyricsPlusResponse) -> Result<Lyrics, Error> {
    if payload.lyrics.len() > MAX_LINES || payload.metadata.agents.len() > MAX_LINES {
        return Err(Error::TooLarge);
    }
    let timed = payload.kind == "Word" || payload.kind == "Line";
    let mut result = Lyrics { voices: payload.voices(), ..Default::default() };
    let mut plain = Vec::with_capacity(payload.lyrics.len());
    let mut word_count = 0;
    for (index, source) in payload.lyrics.iter().enumerate() {
        plain.push(source.text.clone());
        word_count += source.words.len();
        if word_count > MAX_WORDS {
            return Err(Error::TooLarge);
        }
        let Some(time) = source.time.filter(|t| timed && *t >= 0) else { continue };
        let mut line = Line {
            start: milliseconds(time),
            text: source.text.clone(),
            voice: bounded_voice_id(&source.element.singer),
            ..Default::default()
        };
        if source.duration > 0 {
            line.end = line.start + milliseconds(source.duration);
        }
        if payload.kind == "Word" {
            line.words = source.words(time);
        }
        if line.words.is_empty() {
            result.synced.push(line);
            continue;
        }
        let parts = split_background(&line, &source.words);
        let grouped = parts.len() > 1;
        for mut part in parts {
            if grouped {
                part.group = index as i32 + 1;
            }
            result.synced.push(part);
        }
    }
    if result.synced.len() > MAX_LINES {
        return Err(Error::TooLarge);
    }
    if !result.synced.is_empty() && !result.timed() {
        return Err(Error::UntimedSync);
    }
    sort_lines(&mut result.synced);
    result.plain = plain.join("\n");
    if let Ok(length) = ttml_seconds(&payload.metadata.total_duration) {
        result.duration_ms = to_ms(length);
    }
    Ok(result)
}

impl LyricsPlusResponse {
    fn voices(&self) -> BTreeMap<VoiceId, Voice> {
        let mut voices = BTreeMap::new();
        for (name, agent) in &self.metadata.agents {
            let name = if agent.alias.is_empty() { name } else { &agent.alias };
            let id = bounded_voice_id(name);
            if !id.is_empty() {
                voices.insert(id, voice_metadata(&agent.name, &agent.kind));
            }
        }
        voices
    }
}

impl LyricsPlusLine {
    /// Empty unless every syllable is timed inside the line and they spell out its text.
    fn words(&self, line_time: i64) -> Vec<Word> {
        let mut words = Vec::with_capacity(self.words.len());
        for source in &self.words {
            let Some(time) = source.time.filter(|t| *t >= line_time) else { return Vec::new() };
            let mut word = Word { start: milliseconds(time), end: 0.0, text: source.text.clone() };
            if source.duration > 0 {
                word.end = word.start + milliseconds(source.duration);
            }
            words.push(word);
        }
        if words.is_empty() || join_words(&words) != self.text {
            return Vec::new();
        }
        words
    }
}

fn split_background(line: &Line, source: &[LyricsPlusWord]) -> Vec<Line> {
    if !source.iter().any(|w| w.background) {
        return vec![line.clone()];
    }
    let mut parts = Vec::new();
    for background in [false, true] {
        let mut part = Line { voice: line.voice.clone(), background, ..Default::default() };
        part.words =
            line.words.iter().zip(source).filter(|(_, s)| s.background == background).map(|(w, _)| w.clone()).collect();
        part.words = trim_words(part.words);
        if part.words.is_empty() {
            continue;
        }
        part.start = part.words[0].start;
        for word in &part.words {
            part.start = part.start.min(word.start);
            part.end = part.end.max(word.end);
        }
        part.text = join_words(&part.words);
        parts.push(part);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(start: f64, end: f64, text: &str) -> Word {
        Word { start, end, text: text.into() }
    }

    #[test]
    fn word_timing() {
        let mut payload: LyricsPlusResponse = serde_json::from_str(r#"{"type":"Word","lyrics":[{"time":1200,"text":"Hello world","syllabus":[{"time":1200,"duration":400,"text":"Hello "},{"time":1750,"duration":750,"text":"world"}]}]}"#).unwrap();
        let result = decode_lyrics_plus(payload.clone()).unwrap();
        assert_eq!(result.synced[0].start, 1.2);
        assert_eq!(result.synced[0].words, vec![w(1.2, 1.6, "Hello "), w(1.75, 2.5, "world")]);
        payload.lyrics[0].words[0].text = "wrong text".into();
        let result = decode_lyrics_plus(payload).unwrap();
        assert!(
            result.synced[0].words.is_empty() && result.synced[0].text == "Hello world",
            "invalid word timing did not retain the original line"
        );
    }

    #[test]
    fn voices_and_backing() {
        let payload: LyricsPlusResponse = serde_json::from_str(r#"{"type":"Word","metadata":{"agents":{"voice1":{"type":"person","name":"Singer","alias":"v1"}}},"lyrics":[{"time":1000,"duration":4000,"text":"Lead Echo","element":{"singer":"v1"},"syllabus":[{"time":2000,"duration":2000,"text":"Lead "},{"time":1000,"duration":4000,"text":"Echo","isBackground":true}]}]}"#).unwrap();
        let result = decode_lyrics_plus(payload).unwrap();
        let want = vec![
            Line {
                start: 1.0,
                end: 5.0,
                text: "Echo".into(),
                voice: "v1".into(),
                background: true,
                group: 1,
                words: vec![w(1.0, 5.0, "Echo")],
            },
            Line {
                start: 2.0,
                end: 4.0,
                text: "Lead".into(),
                voice: "v1".into(),
                group: 1,
                words: vec![w(2.0, 4.0, "Lead")],
                ..Default::default()
            },
        ];
        assert_eq!(result.synced, want);
        assert_eq!(result.voices["v1"].name, "Singer");
    }

    #[test]
    fn bounds_include_untimed_fallbacks() {
        let mut payload = LyricsPlusResponse { kind: "Word".into(), ..Default::default() };
        for _ in 0..MAX_LINES / 2 {
            payload.lyrics.push(LyricsPlusLine {
                time: Some(0),
                text: "LeadEcho".into(),
                words: vec![
                    LyricsPlusWord { time: Some(0), text: "Lead".into(), ..Default::default() },
                    LyricsPlusWord { time: Some(0), text: "Echo".into(), background: true, ..Default::default() },
                ],
                ..Default::default()
            });
        }
        for _ in 0..MAX_LINES / 2 {
            payload.lyrics.push(LyricsPlusLine { time: Some(0), text: "Untimed".into(), ..Default::default() });
        }
        assert_eq!(decode_lyrics_plus(payload).err(), Some(Error::TooLarge));
    }

    #[test]
    fn a_tribute_band_gets_the_originals_words_without_their_timing() {
        let answer = r#"{"type":"Line","lyrics":[{"time":31611,"text":"Mama take this badge"}],
            "metadata":{"source":"QQ Music"},"processingTime":{"selectedSongMetadata":{"artist":"Guns N' Roses"}}}"#;
        for (artist, timed) in [("Guns N' Roses Tribute Band", false), ("Guns N' Roses", true)] {
            let lyrics = lyrics_plus_for(
                &Request::new(artist, "Knockin' On Heaven's Door"),
                serde_json::from_str(answer).unwrap(),
            )
            .unwrap();
            assert_eq!(!lyrics.synced.is_empty(), timed, "{artist}");
            assert_eq!(lyrics.plain, "Mama take this badge", "{artist}");
        }
    }

    #[test]
    fn all_zero_timing_is_a_miss() {
        let mut payload = LyricsPlusResponse {
            kind: "Word".into(),
            lyrics: vec![
                LyricsPlusLine { time: Some(0), text: "A crumbling Georgian folly".into(), ..Default::default() },
                LyricsPlusLine { time: Some(0), text: "Fantastic shapes absurd".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        assert!(decode_lyrics_plus(payload.clone()).unwrap_err().is_not_found());
        payload.lyrics[1].time = Some(3725);
        assert_eq!(decode_lyrics_plus(payload).unwrap().synced.len(), 2);
    }
}
