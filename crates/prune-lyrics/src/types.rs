//! The lyrics model: [`Lyrics`], [`Line`], [`Word`], [`Voice`], the [`LyricsResult`] a lookup
//! returns, the [`Request`] it takes, and the [`Choice`] list for picking another source.
//! Ported from dux-go/lyrics `types.go`, `attribution.go` and `choice.go`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize, Serializer};

/// Seconds from the start of the track.
pub type Seconds = f64;

/// A provider id such as `"lrclib"`. Built-ins are the associated constants; custom ones come from
/// [`crate::Options::resolve`].
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Provider(pub Cow<'static, str>);

impl Provider {
    pub const LRCLIB: Provider = Provider(Cow::Borrowed("lrclib"));
    pub const BETTER_LYRICS: Provider = Provider(Cow::Borrowed("betterlyrics"));
    pub const LYRICS_PLUS: Provider = Provider(Cow::Borrowed("lyricsplus"));
    pub const UNISON: Provider = Provider(Cow::Borrowed("unison"));
    pub const KUGOU: Provider = Provider(Cow::Borrowed("kugou"));
    pub const YOUTUBE_MUSIC: Provider = Provider(Cow::Borrowed("youtubemusic"));
    /// A [`LyricsResult::source`] and a [`crate::Client::choose`] source, not requestable.
    pub const SIDECAR: Provider = Provider(Cow::Borrowed("sidecar"));

    pub fn new(id: impl Into<String>) -> Self {
        Provider(Cow::Owned(id.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl From<&str> for Provider {
    fn from(id: &str) -> Self {
        Provider::new(id)
    }
}

impl From<String> for Provider {
    fn from(id: String) -> Self {
        Provider::new(id)
    }
}

impl PartialEq<str> for Provider {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Provider {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// Used when [`Request::providers`] is `None`: BetterLyrics, Unison, LyricsPlus, KuGou, LRCLIB,
/// YouTube Music.
pub fn default_providers() -> Vec<Provider> {
    vec![
        Provider::BETTER_LYRICS,
        Provider::UNISON,
        Provider::LYRICS_PLUS,
        Provider::KUGOU,
        Provider::LRCLIB,
        Provider::YOUTUBE_MUSIC,
    ]
}

pub(crate) fn milliseconds(ms: i64) -> Seconds {
    ms as f64 / 1000.0
}

pub(crate) fn to_ms(s: Seconds) -> i64 {
    (s * 1000.0).round() as i64
}

/// A key into [`Lyrics::voices`].
pub type VoiceId = String;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceType {
    Person,
    Group,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<VoiceType>,
}

pub(crate) fn bounded_voice_id(value: &str) -> VoiceId {
    if value.len() > 128 { String::new() } else { value.to_string() }
}

pub(crate) fn voice_metadata(name: &str, kind: &str) -> Voice {
    let name = if name.len() > 512 { String::new() } else { name.to_string() };
    let kind = match kind {
        "person" => Some(VoiceType::Person),
        "group" => Some(VoiceType::Group),
        _ => None,
    };
    Voice { name, kind }
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// Times serialize as JSON numbers; a non-finite one (which no parser produces) becomes 0.
fn finite_seconds<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(if v.is_finite() { *v } else { 0.0 })
}

/// One timed word (or syllable). Concatenating a line's `Word::text` gives `Line::text` exactly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    #[serde(rename = "t", serialize_with = "finite_seconds")]
    pub start: Seconds,
    /// 0 when unknown.
    #[serde(rename = "e", default, skip_serializing_if = "is_zero_f64", serialize_with = "finite_seconds")]
    pub end: Seconds,
    #[serde(rename = "x")]
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    #[serde(rename = "t", serialize_with = "finite_seconds")]
    pub start: Seconds,
    /// 0 when unknown.
    #[serde(rename = "e", default, skip_serializing_if = "is_zero_f64", serialize_with = "finite_seconds")]
    pub end: Seconds,
    #[serde(rename = "x")]
    pub text: String,
    /// Only set for word-synced sources.
    #[serde(rename = "w", default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
    /// A key into [`Lyrics::voices`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: VoiceId,
    /// A backing vocal.
    #[serde(default, skip_serializing_if = "is_false")]
    pub background: bool,
    /// Shared by lines split from one source line (lead + backing vocal). 0 = not grouped.
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub group: i32,
}

/// Identifies the parser that produced a [`Lyrics`] value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceFormat {
    #[default]
    Unknown,
    Lrc,
    Ttml,
    Lyricsfile,
}

/// Credits the source of a result. `text` is the wording the source asks for, if any;
/// `contributor` is the person who submitted the lyrics, when the source credits one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub contributor: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub contributor_url: String,
}

impl Attribution {
    pub fn is_zero(&self) -> bool {
        *self == Attribution::default()
    }

    /// `credit`'s fields where set, else this attribution's.
    pub fn with(&self, credit: &Attribution) -> Attribution {
        fn or(a: &str, b: &str) -> String {
            if a.is_empty() { b.to_string() } else { a.to_string() }
        }
        Attribution {
            name: or(&credit.name, &self.name),
            url: or(&credit.url, &self.url),
            text: or(&credit.text, &self.text),
            contributor: or(&credit.contributor, &self.contributor),
            contributor_url: or(&credit.contributor_url, &self.contributor_url),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lyrics {
    /// Sorted by start, empty if the source has no timing.
    #[serde(default, deserialize_with = "null_as_default")]
    pub synced: Vec<Line>,
    #[serde(default)]
    pub plain: String,
    #[serde(default)]
    pub instrumental: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voices: BTreeMap<VoiceId, Voice>,
    /// Title, artist, album and duration identify the track the lyrics belong to. Parsers fill
    /// what their source carries; callers fill the rest.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub album: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub duration_ms: i64,
    #[serde(skip)]
    pub source: SourceFormat,
    /// Overrides the provider's attribution for these lyrics. [`LyricsResult`] hides it in JSON.
    #[serde(default, rename = "attribution", skip_serializing_if = "Attribution::is_zero")]
    pub credit: Attribution,
    /// The verbatim input `parse_lyricsfile` received.
    #[serde(skip)]
    pub(crate) raw: Option<Vec<u8>>,
}

fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

pub(crate) fn sort_lines(lines: &mut [Line]) {
    // Stable, like Go's sort.SliceStable. NaN never occurs (parsers reject it).
    lines.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
}

pub(crate) fn join_words(words: &[Word]) -> String {
    let mut text = String::new();
    for word in words {
        text.push_str(&word.text);
    }
    text
}

/// Trims leading space off the first word and trailing space off the last, dropping words that
/// end up empty at either end.
pub(crate) fn trim_words(mut words: Vec<Word>) -> Vec<Word> {
    while let Some(first) = words.first_mut() {
        first.text = first.text.trim_start().to_string();
        if !first.text.is_empty() {
            break;
        }
        words.remove(0);
    }
    while let Some(last) = words.last_mut() {
        last.text = last.text.trim_end().to_string();
        if !last.text.is_empty() {
            break;
        }
        words.pop();
    }
    words
}

/// How finely lyrics are timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sync {
    None,
    Line,
    Word,
}

impl Lyrics {
    pub(crate) fn timed(&self) -> bool {
        self.synced
            .iter()
            .any(|line| line.start > 0.0 || line.end > 0.0 || line.words.iter().any(|w| w.start > 0.0 || w.end > 0.0))
    }

    pub fn word_synced(&self) -> bool {
        self.synced.iter().any(|line| !line.words.is_empty())
    }

    /// Words timed to when each ends too (TTML, KRC), not only when it starts.
    pub(crate) fn word_ends(&self) -> bool {
        self.synced.iter().any(|line| line.words.iter().any(|w| w.end > w.start))
    }

    /// No lyrics: not instrumental, no synced lines and blank plain text.
    pub fn is_empty(&self) -> bool {
        !self.instrumental && self.synced.is_empty() && self.plain.trim().is_empty()
    }

    pub fn sync(&self) -> Sync {
        if self.word_synced() {
            Sync::Word
        } else if !self.synced.is_empty() {
            Sync::Line
        } else {
            Sync::None
        }
    }
}

/// What to look up. Artist and title are required; the rest narrows the match.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Rounded to the second. Zero = unknown.
    pub duration: Duration,
    /// Prune's YouTube video id. The YouTube Music provider asks for this video's lyrics directly
    /// instead of searching for the song. Not part of the cache key.
    pub video_id: String,
    /// The track's `file://` URL. A `.lyricsfile.yaml`, `.ttml` or `.lrc` next to it beats every
    /// provider.
    pub file_url: String,
    /// Never hit the network.
    pub cache_only: bool,
    /// Providers in priority order. `None` = [`default_providers`], `Some(vec![])` = local files only.
    pub providers: Option<Vec<Provider>>,
}

pub(crate) const DURATION_SLACK: i64 = 8;

static BRACKETED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[（【][^)\]）】]*[)\]）】]").unwrap());

static COVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(tribute|karaoke|covers?|made (famous|popular) by|originally performed|in the style of)\b")
        .unwrap()
});

impl Request {
    pub fn new(artist: impl Into<String>, title: impl Into<String>) -> Self {
        Request { artist: artist.into(), title: title.into(), ..Default::default() }
    }

    /// Whole seconds, 0 when unknown.
    pub fn seconds(&self) -> i64 {
        ((self.duration.as_secs_f64()).round() as i64).max(0)
    }

    /// Allows for catalogs that time the same recording a few seconds apart.
    pub(crate) fn matches_duration(&self, seconds: i64) -> bool {
        self.duration_gap(seconds) <= DURATION_SLACK
    }

    /// 0 when the request has no duration.
    pub(crate) fn duration_gap(&self, seconds: i64) -> i64 {
        let want = self.seconds();
        if want == 0 {
            return 0;
        }
        (want - seconds).abs()
    }

    /// Provider searches pad their results with other songs by the artist and other people's
    /// uploads.
    pub(crate) fn matches_track(&self, title: &str, artists: &[&str]) -> bool {
        let name = searchable(title);
        if name.is_empty() || !contains_words(&searchable(&self.title), &name) {
            return false;
        }
        let known = searchable(&format!("{} {}", self.artist, self.title));
        !self.covers(&artists.join(" "))
            && artists.iter().any(|artist| {
                let artist = searchable(artist);
                !artist.is_empty() && contains_words(&known, &artist)
            })
    }

    /// Whether this is a cover of `artist`'s recording, whose lyrics are timed to that one.
    /// "Guns N' Roses Tribute Band" has the original's name in its own.
    pub(crate) fn covers(&self, artist: &str) -> bool {
        let is_cover = [&self.artist, &self.title, &self.album].iter().any(|text| COVER.is_match(text));
        is_cover && !artist.is_empty() && !contains_words(&words(artist), &words(&self.artist))
    }

    /// A bracketed note like "(Live)" in `title` that the requested title lacks.
    pub(crate) fn adds_note(&self, title: &str) -> bool {
        let want = self.title.to_lowercase();
        let title = title.to_lowercase();
        BRACKETED.find_iter(&title).any(|note| {
            let inner = note.as_str().trim_matches(|c| "()[]（）【】".contains(c));
            !want.contains(inner)
        })
    }

    /// Query parameters with the given names; album and duration only when known.
    pub(crate) fn query(&self, title: &str, artist: &str, album: &str, duration: &str) -> Vec<(String, String)> {
        let mut query = vec![(title.to_string(), self.title.clone()), (artist.to_string(), self.artist.clone())];
        if !self.album.is_empty() {
            query.push((album.to_string(), self.album.clone()));
        }
        let seconds = self.seconds();
        if seconds > 0 {
            query.push((duration.to_string(), seconds.to_string()));
        }
        query
    }
}

/// Drops notes like "(Radio Edit)", quotes and punctuation.
pub(crate) fn searchable(text: &str) -> String {
    words(&BRACKETED.replace_all(text, " "))
}

fn words(text: &str) -> String {
    let text = text.to_lowercase();
    text.split(|c: char| !c.is_alphabetic() && !c.is_numeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

pub(crate) fn contains_words(text: &str, words: &str) -> bool {
    format!(" {text} ").contains(&format!(" {words} "))
}

/// What a lookup found. No lyrics is `found: false`, not an error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricsResult {
    pub found: bool,
    /// Which provider, or [`Provider::SIDECAR`] for a local file.
    pub source: Provider,
    pub cached: bool,
    pub attribution: Attribution,
    pub lyrics: Lyrics,
}

impl Deref for LyricsResult {
    type Target = Lyrics;
    fn deref(&self) -> &Lyrics {
        &self.lyrics
    }
}

impl DerefMut for LyricsResult {
    fn deref_mut(&mut self) -> &mut Lyrics {
        &mut self.lyrics
    }
}

/// The JSON the DMS shell reads: the lyrics' fields inline, `attribution` the result's (the
/// lyrics' own credit is folded into it and hidden).
impl Serialize for LyricsResult {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            found: bool,
            source: &'a Provider,
            cached: bool,
            #[serde(skip_serializing_if = "Attribution::is_zero")]
            attribution: &'a Attribution,
            synced: &'a [Line],
            plain: &'a str,
            instrumental: bool,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            voices: &'a BTreeMap<VoiceId, Voice>,
            #[serde(skip_serializing_if = "str::is_empty")]
            title: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            artist: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            album: &'a str,
            #[serde(skip_serializing_if = "is_zero_i64")]
            duration_ms: i64,
        }
        let l = &self.lyrics;
        Body {
            found: self.found,
            source: &self.source,
            cached: self.cached,
            attribution: &self.attribution,
            synced: &l.synced,
            plain: &l.plain,
            instrumental: l.instrumental,
            voices: &l.voices,
            title: &l.title,
            artist: &l.artist,
            album: &l.album,
            duration_ms: l.duration_ms,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for LyricsResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Head {
            #[serde(default)]
            found: bool,
            #[serde(default)]
            source: Provider,
            #[serde(default)]
            cached: bool,
            #[serde(default)]
            attribution: Attribution,
        }
        let value = serde_json::Value::deserialize(d)?;
        let head: Head = serde_json::from_value(value.clone()).map_err(serde::de::Error::custom)?;
        let mut lyrics: Lyrics = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        lyrics.credit = Attribution::default();
        Ok(LyricsResult {
            found: head.found,
            source: head.source,
            cached: head.cached,
            attribution: head.attribution,
            lyrics,
        })
    }
}

/// Why a lookup ranks a provider's lyrics below every provider without one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Problem {
    /// A reported track length that differs from the requested one.
    Length,
    /// A line that starts after the requested track ends.
    Overrun,
}

/// One source that has lyrics for a track, as [`crate::Client::choices`] lists them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub source: Provider,
    #[serde(default, skip_serializing_if = "Attribution::is_zero")]
    pub attribution: Attribution,
    pub sync: Sync,
    #[serde(default, skip_serializing_if = "is_false")]
    pub instrumental: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
}
