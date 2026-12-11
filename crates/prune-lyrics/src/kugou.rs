//! KuGou: KRC karaoke lyrics with word timing, LRC when the KRC fails. Ported from `kugou.go`.

use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;

use base64::Engine;
use regex::Regex;
use serde::Deserialize;

use crate::error::Error;
use crate::lrc::{MAX_LINES, MAX_SOURCE_BYTES, MAX_WORDS, decode, parse_lrc};
use crate::providers::{Http, nullable, q};
use crate::script::{is_han, is_hangul, is_hiragana, is_katakana};
use crate::types::{Line, Lyrics, Request, Seconds, Word, join_words, milliseconds, sort_lines, trim_words};

const KUGOU_SONGS_URL: &str = "https://mobileservice.kugou.com/api/v3/search/song";
const KUGOU_SEARCH_URL: &str = "https://lyrics.kugou.com/search";
const KUGOU_DOWNLOAD_URL: &str = "https://lyrics.kugou.com/download";
const KUGOU_INSTRUMENTAL: &str = "纯音乐";

pub(crate) const KRC_KEY: [u8; 16] = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
static KRC_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[(\d+),(\d+)\](.*)").unwrap());
static KRC_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(\d+),(\d+),\d+>([^<]*)").unwrap());
// Go's \s is ASCII.
static KUGOU_TITLE_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\t\n\f\r ]-+[\t\n\f\r ]").unwrap());

#[derive(Deserialize, Default, Clone, Debug)]
pub(crate) struct KugouSong {
    #[serde(rename = "songname", default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(rename = "singername", default, deserialize_with = "nullable")]
    pub singers: String,
    #[serde(default, deserialize_with = "nullable")]
    pub hash: String,
    #[serde(default, deserialize_with = "nullable")]
    pub duration: i64,
}

#[derive(Deserialize, Default, Clone, Debug)]
pub(crate) struct KugouCandidate {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    #[serde(rename = "accesskey", default, deserialize_with = "nullable")]
    pub access_key: String,
    #[serde(default, deserialize_with = "nullable")]
    pub song: String,
    #[serde(rename = "singer", default, deserialize_with = "nullable")]
    pub singers: String,
    /// Milliseconds of the recording the lyrics were timed against.
    #[serde(default, deserialize_with = "nullable")]
    pub duration: i64,
}

#[derive(Deserialize, Default)]
struct SongsData {
    #[serde(default, deserialize_with = "nullable")]
    info: Vec<KugouSong>,
}

#[derive(Deserialize, Default)]
struct Songs {
    #[serde(default, deserialize_with = "nullable")]
    data: SongsData,
}

#[derive(Deserialize, Default)]
struct Candidates {
    #[serde(default, deserialize_with = "nullable")]
    candidates: Vec<KugouCandidate>,
}

#[derive(Deserialize, Default)]
struct Download {
    #[serde(default, deserialize_with = "nullable")]
    content: String,
}

/// KRC carries word timing, LRC only lines.
pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let candidate = kugou_candidate(http, req).await?;
    let mut found = download(http, req, &candidate, "krc", decode_krc).await;
    if found.as_ref().map_or(true, Lyrics::is_empty) {
        found = download(http, req, &candidate, "lrc", parse_lrc).await;
    }
    let mut found = found?;
    if found.duration_ms == 0 {
        found.duration_ms = candidate.duration;
    }
    Ok(found)
}

async fn kugou_candidate(http: &Http, req: &Request) -> Result<KugouCandidate, Error> {
    let keyword = format!("{} {}", req.title, req.artist);
    let query = q(&[("version", "9108"), ("plat", "0"), ("pagesize", "8"), ("showtype", "0"), ("keyword", &keyword)]);
    let songs: Songs = http.get_json(KUGOU_SONGS_URL, &query, Duration::from_secs(4)).await?;
    for song in kugou_songs_for(req, &songs.data.info) {
        match kugou_search(http, req, q(&[("hash", &song.hash)])).await {
            Err(e) if e.is_not_found() => continue,
            other => return other,
        }
    }
    let mut query = q(&[("keyword", &keyword)]);
    let seconds = req.seconds();
    if seconds > 0 {
        query.push(("duration".into(), (seconds * 1000).to_string()));
    }
    kugou_search(http, req, query).await
}

async fn kugou_search(http: &Http, req: &Request, mut query: Vec<(String, String)>) -> Result<KugouCandidate, Error> {
    for (k, v) in [("ver", "1"), ("man", "yes"), ("client", "pc")] {
        query.retain(|(key, _)| key != k);
        query.push((k.into(), v.into()));
    }
    let payload: Candidates = http.get_json(KUGOU_SEARCH_URL, &query, Duration::from_secs(4)).await?;
    kugou_pick(req, &payload.candidates).ok_or(Error::NotFound)
}

/// Search ranks "(Live)" cuts next to the studio take, and a hash's lyric candidates include
/// uploads timed against other recordings.
pub(crate) fn kugou_songs_for(req: &Request, songs: &[KugouSong]) -> Vec<KugouSong> {
    let mut matched: Vec<KugouSong> = songs
        .iter()
        .filter(|song| req.matches_duration(song.duration) && kugou_matches(req, &song.name, &song.singers))
        .cloned()
        .collect();
    matched.sort_by(|a, b| {
        let (na, nb) = (req.adds_note(&a.name), req.adds_note(&b.name));
        if na != nb {
            return if !na { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
        }
        req.duration_gap(a.duration).cmp(&req.duration_gap(b.duration))
    });
    matched
}

fn rounded_seconds(ms: i64) -> i64 {
    (ms + 500) / 1000
}

pub(crate) fn kugou_pick(req: &Request, candidates: &[KugouCandidate]) -> Option<KugouCandidate> {
    let mut best: Option<&KugouCandidate> = None;
    for candidate in candidates {
        let seconds = rounded_seconds(candidate.duration);
        if !kugou_matches(req, &candidate.song, &candidate.singers)
            || (candidate.duration > 0 && !req.matches_duration(seconds))
        {
            continue;
        }
        if best.is_none_or(|b| req.duration_gap(seconds) < req.duration_gap(rounded_seconds(b.duration))) {
            best = Some(candidate);
        }
    }
    best.cloned()
}

fn kugou_matches(req: &Request, title: &str, singers: &str) -> bool {
    let artists: Vec<&str> = singers.split('、').collect();
    req.matches_track(title, &artists)
}

async fn download(
    http: &Http,
    req: &Request,
    candidate: &KugouCandidate,
    format: &str,
    parse: fn(&[u8]) -> Result<Lyrics, Error>,
) -> Result<Lyrics, Error> {
    let query = q(&[
        ("ver", "1"),
        ("client", "pc"),
        ("charset", "utf8"),
        ("fmt", format),
        ("id", &candidate.id),
        ("accesskey", &candidate.access_key),
    ]);
    let payload: Download = http.get_json(KUGOU_DOWNLOAD_URL, &query, Duration::from_secs(4)).await?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(payload.content.as_bytes())
        .map_err(|e| Error::InvalidResponse(e.to_string()))?;
    let parsed = parse(&data)?;
    Ok(tidy_kugou(req, parsed))
}

/// KuGou's karaoke lyrics: "krc1", then zlib data XORed with a fixed key.
pub(crate) fn decode_krc(data: &[u8]) -> Result<Lyrics, Error> {
    let body = data.strip_prefix(b"krc1").ok_or(Error::Krc)?;
    let compressed: Vec<u8> = body.iter().enumerate().map(|(i, b)| b ^ KRC_KEY[i % KRC_KEY.len()]).collect();
    let reader = flate2::read::ZlibDecoder::new(compressed.as_slice());
    let mut text = Vec::new();
    reader.take(MAX_SOURCE_BYTES as u64 + 1).read_to_end(&mut text).map_err(|e| Error::Krc.with_detail(e))?;
    if text.len() > MAX_SOURCE_BYTES {
        return Err(Error::TooLarge);
    }
    parse_krc(&text)
}

impl Error {
    fn with_detail(self, e: std::io::Error) -> Error {
        Error::InvalidResponse(format!("{self}: {e}"))
    }
}

fn parse_krc(data: &[u8]) -> Result<Lyrics, Error> {
    let text = decode(data)?;
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    let mut words = 0;
    for raw in text.split_inclusive('\n') {
        let raw = raw.trim_end_matches(['\r', '\n']);
        let Some(m) = KRC_LINE.captures(raw) else { continue };
        let Some((start, end)) = krc_span(&m[1], &m[2]) else { continue };
        let mut line = Line { start, end, ..Default::default() };
        for word in KRC_WORD.captures_iter(&m[3]) {
            let Some((from, to)) = krc_span(&word[1], &word[2]) else { continue };
            line.words.push(Word { start: start + from, end: start + to, text: word[3].to_string() });
        }
        line.words = trim_words(line.words);
        line.text = join_words(&line.words);
        if line.text.is_empty() {
            continue;
        }
        words += line.words.len();
        if lines.len() >= MAX_LINES || words > MAX_WORDS {
            return Err(Error::TooLarge);
        }
        plain.push(line.text.clone());
        lines.push(line);
    }
    sort_lines(&mut lines);
    Ok(Lyrics { synced: lines, plain: plain.join("\n"), ..Default::default() })
}

fn krc_span(offset: &str, length: &str) -> Option<(Seconds, Seconds)> {
    let start: i64 = offset.parse().ok()?;
    let span: i64 = length.parse().ok()?;
    Some((milliseconds(start), milliseconds(start) + milliseconds(span)))
}

/// Drops the "title - artist" line and "role：name" credits KuGou puts before the lyrics.
/// Either may be missing.
pub(crate) fn tidy_kugou(req: &Request, mut parsed: Lyrics) -> Lyrics {
    if parsed.synced.is_empty() {
        return parsed;
    }
    unescape_kugou(&mut parsed.synced);
    let lines = parsed.synced;
    if lines.len() == 1 && lines[0].text.contains(KUGOU_INSTRUMENTAL) {
        return Lyrics { instrumental: true, ..Default::default() };
    }
    let mut credits = 0;
    while credits < lines.len() && kugou_header_line(&lines[credits].text, credits == 0) {
        credits += 1;
    }
    let lyrics = drop_baked_translations(req, &lines[credits..]);
    let plain = lyrics.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    Lyrics { synced: lyrics, plain, ..Default::default() }
}

/// KuGou escapes both krc and lrc bodies as html, "I&apos;m".
fn unescape_kugou(lines: &mut [Line]) {
    for line in lines {
        line.text = html_escape::decode_html_entities(&line.text).into_owned();
        for word in &mut line.words {
            word.text = html_escape::decode_html_entities(&word.text).into_owned();
        }
    }
}

fn kugou_header_line(text: &str, first: bool) -> bool {
    if text.contains([':', '：']) {
        return true;
    }
    first && KUGOU_TITLE_SEP.is_match(text)
}

/// Some uploads interleave a Chinese translation line after every original line. Only that strict
/// alternation of Han-only lines is dropped, so mixed-language, Japanese and Korean lyrics stay.
fn drop_baked_translations(req: &Request, lines: &[Line]) -> Vec<Line> {
    if has_cjk(&format!("{}{}", req.title, req.artist)) {
        return lines.to_vec();
    }
    let (mut originals, mut translations) = (0, 0);
    for (i, line) in lines.iter().enumerate() {
        if !han_only(&line.text) {
            originals += 1;
        } else if i > 0 && !han_only(&lines[i - 1].text) {
            translations += 1;
        } else {
            return lines.to_vec();
        }
    }
    if translations == 0 || translations * 5 < originals * 4 {
        return lines.to_vec();
    }
    lines.iter().filter(|l| !han_only(&l.text)).cloned().collect()
}

pub(crate) fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| is_han(c) || is_hiragana(c) || is_katakana(c) || is_hangul(c))
}

fn han_only(text: &str) -> bool {
    let mut han = false;
    for c in text.chars() {
        if is_han(c) {
            han = true;
        } else if c.is_alphabetic() {
            return false;
        }
    }
    han
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn encode_krc(text: &str) -> Vec<u8> {
        let mut writer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        writer.write_all(text.as_bytes()).unwrap();
        let mut data = writer.finish().unwrap();
        for (i, b) in data.iter_mut().enumerate() {
            *b ^= KRC_KEY[i % KRC_KEY.len()];
        }
        let mut out = b"krc1".to_vec();
        out.extend(data);
        out
    }

    fn w(start: f64, end: f64, text: &str) -> Word {
        Word { start, end, text: text.into() }
    }

    #[test]
    fn krc() {
        let parsed = decode_krc(&encode_krc("[ti:Song]\n[0,1000]<0,500,0>Song<500,500,0> - Artist\n[1000,1000]<0,1000,0>Lyrics by：Writer\n[2000,1500]<0,500,0>Hello <500,1000,0>world\n")).unwrap();
        let got = tidy_kugou(&Request::default(), parsed);
        let want = vec![Line {
            start: 2.0,
            end: 3.5,
            text: "Hello world".into(),
            words: vec![w(2.0, 2.5, "Hello "), w(2.5, 3.5, "world")],
            ..Default::default()
        }];
        assert_eq!(got.synced, want);
        assert_eq!(got.plain, "Hello world");

        let parsed = decode_krc(&encode_krc("[1589,320317]<0,320317,0>纯音乐，请欣赏\n")).unwrap();
        assert!(tidy_kugou(&Request::default(), parsed).instrumental);
    }

    #[test]
    fn unescapes_html() {
        let parsed = decode_krc(&encode_krc("[0,1000]<0,500,0>I&apos;m <500,500,0>R&amp;B &\n")).unwrap();
        let got = tidy_kugou(&Request::default(), parsed);
        assert_eq!(got.plain, "I'm R&B &");
        assert_eq!(got.synced[0].words[0].text, "I'm ");

        let parsed = parse_lrc(b"[00:06.25]I feel like I&apos;m on the ball today\n").unwrap();
        assert_eq!(tidy_kugou(&Request::default(), parsed).plain, "I feel like I'm on the ball today");
    }

    #[test]
    fn header_shapes() {
        for header in [
            "",
            "[0,80]<0,80,0>作曲 : glass beach\n",
            "[0,34540]<0,34540,0>Smells Like Teen Spirit - Nirvana (涅槃)\n",
            "[0,1370]<0,1370,0>Anti-Hero - Taylor Swift\n[1370,1370]<0,1370,0>Lyrics by：Jack Antonoff\n",
            "[0,1167]<0,260,0>Alexandria <260,260,0>-- <520,260,0>The <780,387,0>Fool\n",
        ] {
            let parsed = decode_krc(&encode_krc(&format!("{header}[5000,1000]<0,1000,0>Na na na\n"))).unwrap();
            assert_eq!(tidy_kugou(&Request::default(), parsed).plain, "Na na na", "{header:?}");
        }
    }

    #[test]
    fn drops_baked_translations() {
        let english = |req: &Request, text: &str| tidy_kugou(req, decode_krc(&encode_krc(text)).unwrap()).plain;
        let roman = Request::new("Alexandria", "The Fool");
        let lemon = Request::new("Kenshi Yonezu", "Lemon");
        assert_eq!(
            english(
                &roman,
                "[0,1000]<0,1000,0>The fool jumps on in\n[1000,500]<0,500,0>愚者纵身跃入\n[2000,1000]<0,1000,0>They say he's a madman\n[3000,500]<0,500,0>世人皆言其疯狂\n"
            ),
            "The fool jumps on in\nThey say he's a madman"
        );
        assert_eq!(
            english(
                &roman,
                "[0,1000]<0,1000,0>Hello baby\n[1000,500]<0,500,0>사랑해\n[2000,500]<0,500,0>영원히\n[3000,1000]<0,1000,0>Hello baby\n"
            ),
            "Hello baby\n사랑해\n영원히\nHello baby"
        );
        assert_eq!(english(&lemon, "[0,1000]<0,1000,0>夢ならば\n[1000,500]<0,500,0>どれほど\n"), "夢ならば\nどれほど");
        assert_eq!(
            english(
                &lemon,
                "[0,1000]<0,1000,0>yume naraba\n[1000,500]<0,500,0>夢ならば\n[2000,1000]<0,1000,0>dorehodo\n[3000,500]<0,500,0>どれほど\n"
            ),
            "yume naraba\n夢ならば\ndorehodo\nどれほど"
        );
        assert_eq!(
            english(
                &roman,
                "[0,1000]<0,1000,0>saranghae\n[1000,500]<0,500,0>사랑해\n[2000,1000]<0,1000,0>yeongwonhi\n[3000,500]<0,500,0>영원히\n"
            ),
            "saranghae\n사랑해\nyeongwonhi\n영원히"
        );
    }

    #[test]
    fn prefers_the_studio_take_and_its_timing() {
        let req = Request {
            artist: "DragonForce".into(),
            title: "Fields Of Despair".into(),
            duration: Duration::from_secs(325),
            ..Default::default()
        };
        let song = |name: &str, hash: &str, duration| KugouSong {
            name: name.into(),
            singers: "DragonForce".into(),
            hash: hash.into(),
            duration,
        };
        let songs = kugou_songs_for(
            &req,
            &[
                song("Fields Of Despair (Live)", "live", 331),
                song("Fields Of Despair", "studio", 325),
                song("Fields of Despair", "long", 355),
            ],
        );
        assert!(songs.len() == 2 && songs[0].hash == "studio", "songs = {songs:?}");
        let cand = |id: &str, name: &str, duration| KugouCandidate {
            id: id.into(),
            song: name.into(),
            singers: "DragonForce".into(),
            duration,
            ..Default::default()
        };
        let candidate = kugou_pick(
            &req,
            &[
                cand("long", "Fields of Despair", 355000),
                cand("live", "Fields Of Despair", 331520),
                cand("studio", "Fields Of Despair", 325172),
            ],
        );
        assert_eq!(candidate.unwrap().id, "studio");
        assert!(
            kugou_pick(&req, &[cand("long", "Fields of Despair", 355000)]).is_none(),
            "picked lyrics timed for a 355s recording"
        );
    }
}
