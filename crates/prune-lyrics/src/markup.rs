//! No returned text can open an html tag, and commas glued to the next word get a space.
//! Ported from `markup.go`.

use std::sync::LazyLock;

use regex::Regex;
use regex::bytes::Regex as BytesRegex;

use crate::credits::drop_credits;
use crate::types::{Line, LyricsResult, join_words};

// Per the WHATWG tag open state, "<" starts markup only before an ASCII letter, "/", "!" or "?".
static MARKUP_TAG: LazyLock<BytesRegex> = LazyLock::new(|| BytesRegex::new(r"<[A-Za-z/!?][^<>]*>").unwrap());
static MARKUP_OPEN: LazyLock<BytesRegex> = LazyLock::new(|| BytesRegex::new(r"<[A-Za-z/!?]").unwrap());
// A comma glued to the next word, as KuGou sends both "a,b" and "天黑了，我想你了". Periods are
// left alone since they occur inside abbreviations, filenames and versions. (Go's \s is ASCII.)
static COMMA_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[，,][^\t\n\f\r \p{P}]").unwrap());

impl LyricsResult {
    /// A copy with markup stripped from every text, commas spaced and the credits before the
    /// lyrics dropped.
    pub(crate) fn without_markup(&self) -> LyricsResult {
        let mut clean = self.clone();
        let mut changed = false;
        let mut strip = |text: &str| -> String {
            let stripped = strip_markup(text);
            changed |= stripped != text;
            stripped
        };
        clean.attribution.name = strip(&self.attribution.name);
        clean.attribution.text = strip(&self.attribution.text);
        clean.attribution.contributor = strip(&self.attribution.contributor);
        clean.lyrics.plain = space_after_comma(&strip(&self.lyrics.plain));
        clean.lyrics.title = strip(&self.lyrics.title);
        clean.lyrics.artist = strip(&self.lyrics.artist);
        clean.lyrics.album = strip(&self.lyrics.album);
        for voice in clean.lyrics.voices.values_mut() {
            voice.name = strip(&voice.name);
        }
        changed |= clean.lyrics.plain != self.lyrics.plain;
        for (i, line) in self.lyrics.synced.iter().enumerate() {
            clean.lyrics.synced[i] = space_line(strip_line(line.clone()));
            changed |= clean.lyrics.synced[i].text != line.text;
        }
        changed |= drop_credits(&mut clean.lyrics);
        if changed {
            clean.lyrics.raw = None;
        }
        clean
    }
}

pub(crate) fn space_after_comma(text: &str) -> String {
    let matches: Vec<_> = COMMA_SPACE.find_iter(text).collect();
    if matches.is_empty() {
        return text.to_string();
    }
    let mut spaced = String::with_capacity(text.len() + matches.len());
    let mut from = 0;
    for m in matches {
        let comma_size = text[m.start()..].chars().next().map_or(1, char::len_utf8);
        let split = m.start() + comma_size;
        if between_digits(&text[..m.start()], &text[split..]) {
            continue;
        }
        spaced.push_str(&text[from..split]);
        spaced.push(' ');
        from = split;
    }
    spaced.push_str(&text[from..]);
    spaced
}

fn between_digits(before: &str, after: &str) -> bool {
    let last = before.chars().next_back();
    let first = after.chars().next();
    matches!((last, first), (Some(a), Some(b)) if a.is_numeric() && b.is_numeric())
}

/// Puts the space after the word carrying the comma and rebuilds the text from the words.
pub(crate) fn space_line(mut line: Line) -> Line {
    if line.words.is_empty() {
        line.text = space_after_comma(&line.text);
        return line;
    }
    for i in 0..line.words.len() {
        line.words[i].text = space_after_comma(&line.words[i].text);
        if i + 1 < line.words.len() && glued_comma(&line.words[i].text, &line.words[i + 1].text) {
            line.words[i].text.push(' ');
        }
    }
    line.text = join_words(&line.words);
    line
}

fn glued_comma(word: &str, next: &str) -> bool {
    let Some(before) = word.strip_suffix(',').or_else(|| word.strip_suffix('，')) else { return false };
    !next.starts_with(' ') && !between_digits(before, next)
}

pub(crate) fn strip_markup(text: &str) -> String {
    if !MARKUP_OPEN.is_match(text.as_bytes()) {
        return text.to_string();
    }
    let (stripped, _) = cut_markup(text.as_bytes().to_vec(), None);
    String::from_utf8_lossy(&stripped).into_owned()
}

/// Cuts the joined words so a tag split across words goes too.
pub(crate) fn strip_line(mut line: Line) -> Line {
    if line.words.is_empty() {
        line.text = strip_markup(&line.text);
        return line;
    }
    let joined = join_words(&line.words);
    if !MARKUP_OPEN.is_match(joined.as_bytes()) {
        return line;
    }
    let mut owners = Vec::with_capacity(joined.len());
    for (i, word) in line.words.iter().enumerate() {
        owners.extend(std::iter::repeat_n(i, word.text.len()));
    }
    let (text, owners) = cut_markup(joined.into_bytes(), Some(owners));
    let owners = owners.unwrap_or_default();
    let mut words = Vec::with_capacity(line.words.len());
    let mut start = 0;
    while start < text.len() {
        let mut end = start;
        while end < text.len() && owners[end] == owners[start] {
            end += 1;
        }
        let mut word = line.words[owners[start]].clone();
        word.text = String::from_utf8_lossy(&text[start..end]).into_owned();
        words.push(word);
        start = end;
    }
    line.words = words;
    line.text = join_words(&line.words);
    line
}

/// Repeats until no cut exposes a new tag opener. `owners`, if set, moves with the text.
fn cut_markup(mut text: Vec<u8>, mut owners: Option<Vec<usize>>) -> (Vec<u8>, Option<Vec<usize>>) {
    loop {
        let mut cuts: Vec<(usize, usize)> = MARKUP_TAG.find_iter(&text).map(|m| (m.start(), m.end())).collect();
        if cuts.is_empty() {
            cuts = MARKUP_OPEN.find_iter(&text).map(|m| (m.start(), m.start() + 1)).collect();
        }
        if cuts.is_empty() {
            return (text, owners);
        }
        let mut kept_text = Vec::with_capacity(text.len());
        let mut kept_owners = owners.as_ref().map(|o| Vec::with_capacity(o.len()));
        let mut from = 0;
        cuts.push((text.len(), text.len()));
        for (start, end) in cuts {
            kept_text.extend_from_slice(&text[from..start]);
            if let (Some(kept), Some(owners)) = (&mut kept_owners, &owners) {
                kept.extend_from_slice(&owners[from..start]);
            }
            from = end;
        }
        text = kept_text;
        owners = kept_owners;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{isolate, stub};
    use crate::lyricsfile::parse_lyricsfile;
    use crate::types::{Lyrics, Provider, Request, Voice, Word};
    use std::sync::Arc;

    fn w(start: f64, text: &str) -> Word {
        Word { start, end: 0.0, text: text.into() }
    }

    #[test]
    fn strips_markup() {
        for (input, want) in [
            ("I <3 you", "I <3 you"),
            ("R&B &lt;b&gt; < 5", "R&B &lt;b&gt; < 5"),
            ("I <i>feel</i> fine", "I feel fine"),
            ("<script>alert(1)</script>", "alert(1)"),
            ("<<script>script>alert(1)", "alert(1)"),
            ("<img src=x onerror=alert(1)", "img src=x onerror=alert(1)"),
            ("you </3 me", "you /3 me"),
            ("<!-- x --> <!doctype> <?php", "  ?php"),
            ("<<<a", "a"),
            ("<ü>", "<ü>"),
        ] {
            let got = strip_markup(input);
            assert!(
                got == want && !MARKUP_OPEN.is_match(got.as_bytes()),
                "strip_markup({input:?}) = {got:?}, want {want:?}"
            );
        }
    }

    #[test]
    fn strip_line_across_words() {
        let line = Line {
            text: "a <scr ipt>b <".into(),
            words: vec![w(1.0, "a <scr "), w(2.0, "ipt>"), w(3.0, "b <")],
            ..Default::default()
        };
        let got = strip_line(line);
        assert_eq!(got, Line { text: "a b <".into(), words: vec![w(1.0, "a "), w(3.0, "b <")], ..Default::default() });

        let line = Line { text: "x <b".into(), words: vec![w(1.0, "x <"), w(2.0, "b")], ..Default::default() };
        let got = strip_line(line);
        assert!(got.text == "x b" && join_words(&got.words) == got.text, "got {got:?}");
    }

    #[tokio::test]
    async fn lookup_strips_markup() {
        let client = isolate();
        let words = vec![w(1.0, "<b>hi</b> "), w(2.0, "<img src=x>")];
        let source = words.clone();
        stub(
            &client,
            Arc::new(move |_, _| {
                let words = source.clone();
                Box::pin(async move {
                    Ok(Lyrics {
                        synced: vec![Line { start: 1.0, text: join_words(&words), words, ..Default::default() }],
                        plain: "<script>hi</script>".into(),
                        voices: [("v1".to_string(), Voice { name: "<i>Lead</i>".into(), kind: None })].into(),
                        ..Default::default()
                    })
                })
            }),
        );
        for _ in 0..2 {
            let result = client
                .lookup(&Request {
                    artist: "a".into(),
                    title: "b".into(),
                    providers: Some(vec![Provider::LRCLIB]),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert!(
                result.plain == "hi"
                    && result.synced[0].text == "hi "
                    && result.synced[0].words.len() == 1
                    && result.voices["v1"].name == "Lead",
                "result={result:?}"
            );
        }
        assert_eq!(words[0].text, "<b>hi</b> ");
    }

    #[test]
    fn spaces_after_comma() {
        for (input, want) in [
            ("in your city,baby", "in your city, baby"),
            ("天黑了，我想你了", "天黑了， 我想你了"),
            ("one, two", "one, two"),
            ("wait,...", "wait,..."),
            ("50,000 people", "50,000 people"),
            ("1,2,3,go", "1,2,3, go"),
            ("10,baby", "10, baby"),
        ] {
            assert_eq!(space_after_comma(input), want, "{input:?}");
        }
    }

    #[test]
    fn space_line_copies_words() {
        let words = vec![w(1.0, "city,"), w(2.0, "baby "), w(3.0, "50,"), w(4.0, "000")];
        let got = space_line(Line { text: join_words(&words), words: words.clone(), ..Default::default() });
        assert!(got.text == "city, baby 50,000" && join_words(&got.words) == got.text, "got {got:?}");
        assert_eq!(words[0].text, "city,");
    }

    #[test]
    fn space_after_comma_drops_verbatim_lyricsfile() {
        let parsed =
            parse_lyricsfile(b"version: '1.0'\nmetadata: {title: t, artist: a}\nplain: |\n  city,baby\n").unwrap();
        let clean = LyricsResult { lyrics: parsed, ..Default::default() }.without_markup();
        let out = String::from_utf8(clean.as_lyricsfile().unwrap()).unwrap();
        assert!(clean.plain == "city, baby\n" && out.contains("city, baby"), "plain={:?} out={out}", clean.plain);
    }
}
