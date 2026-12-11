//! File and folder names as Pear's downloader makes them: `Artist - Title.ext`, run through
//! `filenamify` (reserved characters replaced, at most 255 characters), and Pear's `cleanupName`
//! for YouTube-style titles and channel names.

const RESERVED: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// `filenamify(name, { replacement, maxLength })`: reserved and control characters become
/// `replacement`, repeats of it collapse, it's trimmed from both ends, `.`/`..` and Windows
/// device names are made safe, and the result is cut to `max_len` characters keeping the
/// extension.
pub fn filenamify(name: &str, replacement: &str, max_len: usize) -> String {
    let mut s = String::with_capacity(name.len());
    for c in name.chars() {
        if RESERVED.contains(&c) || c.is_control() {
            s.push_str(replacement);
        } else {
            s.push(c);
        }
    }
    if !replacement.is_empty() {
        let double = replacement.repeat(2);
        while s.contains(&double) {
            s = s.replace(&double, replacement);
        }
        if s.chars().count() > 1 {
            while s.starts_with(replacement) {
                s.drain(..replacement.len());
            }
            while s.ends_with(replacement) && !s.is_empty() {
                s.truncate(s.len() - replacement.len());
            }
        }
    }
    if s == "." || s == ".." || s.chars().all(|c| c == '.') {
        s = replacement.to_owned();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        s.push_str(replacement);
    }
    truncate_keep_ext(&s, max_len)
}

fn truncate_keep_ext(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        return s.to_owned();
    }
    let (stem, ext) = match s.rfind('.') {
        Some(i) if i > 0 && s.len() - i <= 16 => (&s[..i], &s[i..]),
        _ => (s, ""),
    };
    let keep = max_len.saturating_sub(ext.chars().count());
    let mut out: String = stem.chars().take(keep).collect();
    out.push_str(ext);
    out
}

/// Pear's track file name: `Artist - Title.ext` (or `Title.ext` without an artist).
pub fn track_file_name(artist: &str, title: &str, ext: &str) -> String {
    let base = if artist.is_empty() { title.to_owned() } else { format!("{artist} - {title}") };
    filenamify(&format!("{base}.{ext}"), "_", 255)
}

/// Pear's playlist folder name (`filenamify(title, { replacement: ' ' })`, default length 100).
pub fn folder_name(title: &str) -> String {
    let f = filenamify(title, " ", 100);
    if f.trim().is_empty() { "NO_TITLE".into() } else { f }
}

fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let n = suffix.len();
    (s.len() >= n && s.is_char_boundary(s.len() - n) && s[s.len() - n..].eq_ignore_ascii_case(suffix))
        .then(|| &s[..s.len() - n])
}

/// Whether a bracketed group's inner text is one Pear's `cleanupName` removes. `at_end`: the
/// group ends the string (some patterns only match there).
fn removable_group(inner: &str, at_end: bool) -> bool {
    let i = inner.trim().to_lowercase();
    let words: Vec<&str> = i.split_whitespace().collect();
    if i.starts_with("official") {
        return true;
    }
    if matches!(
        words.as_slice(),
        ["lyric" | "lyrics" | "visualizer" | "audio"] | ["lyric" | "lyrics" | "visualizer" | "audio", "video"]
    ) {
        return true;
    }
    if i.starts_with("lyricsvideo") || i.starts_with("lyricvideo") || i == "audiovideo" || i == "visualizervideo" {
        return true;
    }
    if matches!(i.as_str(), "performance video" | "clip official" | "video version") {
        return true;
    }
    at_end
        && (matches!(words.as_slice(), ["hd" | "hq"] | ["hd" | "hq", "audio"])
            || i == "hdaudio"
            || i == "hqaudio"
            || i == "live"
            || matches!(words.as_slice(), ["4k"] | ["4k", "upgrade"])
            || i == "4kupgrade")
}

/// Pear's `cleanupName`: drops ` - Topic` / `VEVO` from channel names and `(Official Video)`,
/// `[Lyrics]`, `(Visualizer)`, `(HD)`, `(Live)`… from titles.
pub fn cleanup_name(name: &str) -> String {
    let mut s = name.to_owned();
    if let Some(r) = strip_suffix_ci(&s, "- topic") {
        s = r.trim_end().to_owned();
    }
    if let Some(r) = strip_suffix_ci(&s, "vevo") {
        s = r.trim_end().to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        let after = &rest[open + 1..];
        let Some(close) = after.find([')', ']']) else { break };
        let inner = &after[..close];
        let tail = &after[close + 1..];
        if removable_group(inner, tail.is_empty()) {
            out.push_str(rest[..open].trim_end());
        } else {
            out.push_str(&rest[..open + 1 + close + 1]);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenamify_like_pear() {
        assert_eq!(filenamify("AC/DC - Back In Black.opus", "_", 255), "AC_DC - Back In Black.opus");
        assert_eq!(filenamify("What? <Really>: \"yes\"|*.m4a", "_", 255), "What_ _Really_ _yes_.m4a");
        assert_eq!(filenamify("a\u{0}\u{1}b", "_", 255), "a_b");
        assert_eq!(filenamify("//x//", "_", 255), "x");
        assert_eq!(filenamify("..", "_", 255), "_");
        assert_eq!(filenamify("con.opus", "_", 255), "con.opus_");
        let long = format!("{}.opus", "é".repeat(300));
        let f = filenamify(&long, "_", 255);
        assert_eq!(f.chars().count(), 255);
        assert!(f.ends_with(".opus"));
    }

    #[test]
    fn names() {
        assert_eq!(track_file_name("Daft Punk", "One More Time", "opus"), "Daft Punk - One More Time.opus");
        assert_eq!(track_file_name("", "Intro", "m4a"), "Intro.m4a");
        assert_eq!(folder_name("My: Mix/2024"), "My Mix 2024");
        assert_eq!(folder_name("///"), "NO_TITLE");
    }

    #[test]
    fn cleanup() {
        assert_eq!(cleanup_name("Rick Astley - Topic"), "Rick Astley");
        assert_eq!(cleanup_name("RickAstleyVEVO"), "RickAstley");
        assert_eq!(cleanup_name("Never Gonna Give You Up (Official Music Video)"), "Never Gonna Give You Up");
        assert_eq!(cleanup_name("Song [Lyrics]"), "Song");
        assert_eq!(cleanup_name("Song (Lyric Video) (feat. X)"), "Song (feat. X)");
        assert_eq!(cleanup_name("Song (Live)"), "Song");
        assert_eq!(cleanup_name("Song (Live) Remix"), "Song (Live) Remix");
        assert_eq!(cleanup_name("Song (HD Audio)"), "Song");
        assert_eq!(cleanup_name("Song (Remastered 2011)"), "Song (Remastered 2011)");
    }
}
