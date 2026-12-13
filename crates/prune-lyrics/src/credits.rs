//! The credits some sources put before the lyrics ("Lyrics by: …", "作词 : …"), dropped from
//! every source's synced and plain lyrics.

use std::sync::LazyLock;

use regex::Regex;

use crate::types::Lyrics;

static CREDIT: LazyLock<Regex> = LazyLock::new(|| {
    let role = r"(?:lyrics|lyricists?|words|music|composers?|composition|composed|written|writers?|songwriters?|arrangers?|arranged|arrangement|(?:co-|executive )?producers?|produced|mix(?:ed|ing)?|master(?:ed|ing)?|engineers?|engineered|recorded|recording|(?:backing )?vocals?|guitars?|bass|drums|keyboards?|piano|strings|programming|publishers?|published|label|op|sp|作词|作詞|作曲|编曲|編曲|词曲|詞曲|词|詞|曲|制作人|製作人|制作|製作|监制|監製|出品人|出品|发行|發行|混音|母带|母帶|录音|錄音|和声|和聲|吉他|贝斯|貝斯|鼓|键盘|鍵盤|弦乐|弦樂|配唱|人声|人聲|原唱|歌词|歌詞|策划|策劃|企划|企劃|统筹|統籌)";
    Regex::new(&format!(
        r"(?i)^\s*{role}(?:\s*(?:&|and|/|,|、|・)\s*{role})*(?:\s+by)?\s*[:：]|^\s*(?:lyrics|music|words|written|composed|produced|arranged)\s+by\s+\S"
    ))
    .unwrap()
});

pub(crate) fn is_credit(text: &str) -> bool {
    CREDIT.is_match(text)
}

/// Drops the credit lines before the first sung line, unless the lyrics are nothing but credits.
pub(crate) fn drop_credits(lyrics: &mut Lyrics) -> bool {
    let mut changed = false;
    let credits = lyrics.synced.iter().take_while(|l| is_credit(&l.text)).count();
    if credits > 0 && credits < lyrics.synced.len() {
        lyrics.synced.drain(..credits);
        changed = true;
    }
    let lines: Vec<&str> = lyrics.plain.lines().collect();
    let credits = lines.iter().take_while(|l| l.trim().is_empty() || is_credit(l)).count();
    if credits > 0 && lines[credits..].iter().any(|l| !l.trim().is_empty()) {
        lyrics.plain = lines[credits..].join("\n");
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Line;

    #[test]
    fn credits_are_roles_before_a_colon() {
        for credit in [
            "Lyrics by：Jack Antonoff",
            "作词 : 周杰伦",
            "作曲：林俊杰",
            "Music & Lyrics: Someone",
            "Written by Taylor Swift",
            "Produced by: Max Martin",
            "OP: Sony Music",
            "Mixed By : Serban Ghenea",
        ] {
            assert!(is_credit(credit), "{credit}");
        }
        for line in
            ["Like the legend of the phoenix", "Words don't come easy", "Music sounds better with you", "曲终人散"]
        {
            assert!(!is_credit(line), "{line}");
        }
    }

    #[test]
    fn only_credits_before_the_lyrics_go() {
        let line = |t: f64, x: &str| Line { start: t, text: x.into(), ..Default::default() };
        let mut lyrics = Lyrics {
            synced: vec![line(0.0, "作词 : A"), line(0.5, "作曲 : B"), line(12.0, "Hello"), line(14.0, "Music: later")],
            plain: "Lyrics by: A\n\nHello\nMusic: later".into(),
            ..Default::default()
        };
        assert!(drop_credits(&mut lyrics));
        assert_eq!(lyrics.synced.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Hello", "Music: later"]);
        assert_eq!(lyrics.plain, "Hello\nMusic: later");

        let mut only =
            Lyrics { synced: vec![line(0.0, "作词 : A")], plain: "作词 : A".into(), ..Default::default() };
        assert!(!drop_credits(&mut only));
        assert_eq!(only.synced.len(), 1);
    }
}
