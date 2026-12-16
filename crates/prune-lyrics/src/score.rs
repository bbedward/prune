//! Ranking several providers' answers: plausible length first, then timing, then agreement
//! with YouTube Music's timing for the video playing, then agreement between timelines, then
//! words timed to their ends, then provider order. Ported from `score.go`.

use crate::types::{Line, Lyrics, LyricsResult, Problem, Provider, Request, Seconds, milliseconds, searchable};

const END_SLACK: Seconds = 3.0;
// Catalogs round lengths to whole seconds, so short tracks need the floor.
const MIN_LENGTH_SLACK: Seconds = 2.0;
const MIN_AGREE_BAND: Seconds = 0.25;
const MIN_AGREE_LINES: usize = 3;
// YouTube Music's lines may start a little before the voice; further off, lyrics were timed to another master.
const REFERENCE_SLACK: Seconds = 0.5;
const LENGTH_SHARE: f64 = 0.01;
// Gaps within one band count as agreement, so provider order decides between them.
const AGREE_BAND_SHARE: f64 = 0.001;
// Bounds the LCS table, which is quadratic in line count, against oversized provider responses.
const MAX_ALIGN_CELLS: usize = 250_000;

struct Candidate<'a> {
    priority: usize,
    result: &'a LyricsResult,
    cues: Vec<&'a Line>,
    plausible: bool,
    verified: bool,
    timed: bool,
    word_ends: bool,
    nearest: Seconds,
    in_step: bool,
}

/// Prefers lyrics whose reported length matches the track, then the ones in step with YouTube
/// Music's lyrics for the video playing, which are timed to its audio, then the ones whose timing
/// sits closest to another provider's. Among those that agree, words timed to their ends win, then
/// provider order. `responses` is
/// indexed by priority; `None` or not-found entries are skipped.
pub(crate) fn pick(req: &Request, responses: &[Option<&LyricsResult>]) -> Option<LyricsResult> {
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for (i, response) in responses.iter().enumerate() {
        let Some(result) = response.filter(|r| r.found) else { continue };
        let lines = cues(&result.lyrics);
        candidates.push(Candidate {
            priority: i,
            result,
            timed: !lines.is_empty(),
            word_ends: result.lyrics.word_ends(),
            cues: lines,
            plausible: problem_with(req, &result.lyrics).is_none(),
            verified: req.seconds() > 0 && result.lyrics.duration_ms > 0,
            nearest: f64::INFINITY,
            in_step: true,
        });
    }
    if candidates.is_empty() {
        return None;
    }
    if let Some(reference) = reference(req, &candidates).filter(|&r| !outvoted(&candidates, r)) {
        for i in 0..candidates.len() {
            let gap = median_gap(&candidates[i].cues, &candidates[reference].cues);
            candidates[i].in_step = gap.is_none_or(|gap| gap <= REFERENCE_SLACK);
        }
    }
    for i in 0..candidates.len() {
        for j in i + 1..candidates.len() {
            if !candidates[i].plausible || !candidates[j].plausible {
                continue;
            }
            let Some(gap) = median_gap(&candidates[i].cues, &candidates[j].cues) else { continue };
            candidates[i].nearest = candidates[i].nearest.min(gap);
            candidates[j].nearest = candidates[j].nearest.min(gap);
        }
    }
    let band = MIN_AGREE_BAND.max(req.seconds() as f64 * AGREE_BAND_SHARE);
    let mut best = 0;
    for i in 1..candidates.len() {
        if outranks(&candidates[i], &candidates[best], band) {
            best = i;
        }
    }
    Some(candidates[best].result.clone())
}

/// YouTube Music's lyrics when they are for the video playing rather than a search's song.
fn reference(req: &Request, candidates: &[Candidate<'_>]) -> Option<usize> {
    if req.video_id.is_empty() {
        return None;
    }
    candidates.iter().position(|c| c.result.source == Provider::YOUTUBE_MUSIC && c.timed && c.plausible)
}

/// Whether two other catalogs agree with each other and not with YouTube Music's timing: then its
/// lyrics for this video were timed to another master.
fn outvoted(candidates: &[Candidate<'_>], reference: usize) -> bool {
    let cues = &candidates[reference].cues;
    let off: Vec<&Candidate<'_>> = candidates
        .iter()
        .enumerate()
        .filter(|&(i, c)| {
            i != reference && c.plausible && median_gap(&c.cues, cues).is_some_and(|gap| gap > REFERENCE_SLACK)
        })
        .map(|(_, c)| c)
        .collect();
    off.iter().enumerate().any(|(i, a)| {
        off[i + 1..].iter().any(|b| {
            catalog(&a.result.source) != catalog(&b.result.source)
                && median_gap(&a.cues, &b.cues).is_some_and(|gap| gap <= REFERENCE_SLACK)
        })
    })
}

/// Better Lyrics and LyricsPlus both serve Apple Music's lyrics, so they agree as one.
fn catalog(provider: &Provider) -> &Provider {
    if *provider == Provider::LYRICS_PLUS { &Provider::BETTER_LYRICS } else { provider }
}

fn outranks(a: &Candidate<'_>, b: &Candidate<'_>, band: Seconds) -> bool {
    if a.plausible != b.plausible {
        return a.plausible;
    }
    if a.timed != b.timed {
        return a.timed;
    }
    if a.verified != b.verified {
        return a.verified;
    }
    if a.in_step != b.in_step {
        return a.in_step;
    }
    let (band_a, band_b) = ((a.nearest / band).floor(), (b.nearest / band).floor());
    if band_a != band_b {
        return band_a < band_b;
    }
    if a.word_ends != b.word_ends {
        return a.word_ends;
    }
    a.priority < b.priority
}

pub(crate) fn cues(lyrics: &Lyrics) -> Vec<&Line> {
    lyrics.synced.iter().filter(|line| !line.background && !line.text.trim().is_empty()).collect()
}

/// Lyrics timed for another cut, such as a music video with intro footage.
pub(crate) fn problem_with(req: &Request, lyrics: &Lyrics) -> Option<Problem> {
    let want = req.seconds() as Seconds;
    if want == 0.0 {
        return None;
    }
    let reported = milliseconds(lyrics.duration_ms);
    if lyrics.duration_ms > 0 && (reported - want).abs() > MIN_LENGTH_SLACK.max(want * LENGTH_SHARE) {
        return Some(Problem::Length);
    }
    let lines = cues(lyrics);
    if let Some(last) = lines.last()
        && last.start > want + END_SLACK
    {
        return Some(Problem::Overrun);
    }
    None
}

/// Aligns lines by text and compares their starts. A constant offset or a drift both raise the
/// median.
fn median_gap(a: &[&Line], b: &[&Line]) -> Option<Seconds> {
    let mut gaps = aligned_gaps(a, b);
    if gaps.len() < MIN_AGREE_LINES {
        return None;
    }
    gaps.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    Some(gaps[gaps.len() / 2])
}

fn aligned_gaps(a: &[&Line], b: &[&Line]) -> Vec<Seconds> {
    if a.len() * b.len() > MAX_ALIGN_CELLS {
        return Vec::new();
    }
    let text_a: Vec<String> = a.iter().map(|l| searchable(&l.text)).collect();
    let text_b: Vec<String> = b.iter().map(|l| searchable(&l.text)).collect();
    // Longest common subsequence keeps repeated choruses paired in order.
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if !text_a[i].is_empty() && text_a[i] == text_b[j] {
                table[i + 1][j + 1] + 1
            } else if table[i + 1][j] >= table[i][j + 1] {
                table[i + 1][j]
            } else {
                table[i][j + 1]
            };
        }
    }
    let mut gaps = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if !text_a[i].is_empty() && text_a[i] == text_b[j] {
            gaps.push((a[i].start - b[j].start).abs());
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    gaps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{isolate, stub};
    use crate::lrc::parse_lrc;
    use crate::lyricsplus::{LyricsPlusResponse, decode_lyrics_plus};
    use crate::ttml::parse_ttml;
    use crate::types::{Provider, Word, to_ms};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    fn timeline(offset: Seconds, words: bool, starts: &[Seconds]) -> Lyrics {
        let texts = [
            "Riding for the battlefield",
            "Fury of the darkest evil",
            "Far beyond the boundaries",
            "On the road to lands unknown",
            "Through the caverns",
        ];
        let mut lyrics = Lyrics::default();
        for (i, start) in starts.iter().enumerate() {
            let mut line = Line { start: start + offset, text: texts[i % texts.len()].into(), ..Default::default() };
            if words {
                line.words = vec![Word { start: line.start, end: 0.0, text: line.text.clone() }];
            }
            lyrics.synced.push(line);
        }
        lyrics
    }

    fn word_ends(mut lyrics: Lyrics) -> Lyrics {
        for word in lyrics.synced.iter_mut().flat_map(|line| line.words.iter_mut()) {
            word.end = word.start + 1.0;
        }
        lyrics
    }

    fn with_length(mut lyrics: Lyrics, seconds: Seconds) -> Lyrics {
        lyrics.duration_ms = to_ms(seconds);
        lyrics
    }

    #[test]
    fn sources_report_track_length() {
        let plus: LyricsPlusResponse = serde_json::from_str(
            r#"{"type":"Line","metadata":{"totalDuration":"3:21.570"},"lyrics":[{"time":1200,"text":"Hello"}]}"#,
        )
        .unwrap();
        let cases: Vec<(&str, Result<Lyrics, crate::Error>, i64)> = vec![
            ("ttml body", parse_ttml(br#"<tt xmlns="http://www.w3.org/ns/ttml"><body dur="6:46.827"><div><p begin="51.301" end="54.244">We are riding</p></div></body></tt>"#), 406_827),
            ("lrc length tag", parse_lrc(b"[length: 03:25.50]\n[00:11]What a thrill"), 205_500),
            ("lyricsplus metadata", decode_lyrics_plus(plus), 201_570),
        ];
        for (name, lyrics, want) in cases {
            assert_eq!(lyrics.unwrap().duration_ms, want, "{name}");
        }
    }

    #[tokio::test]
    async fn pick_ranks_timeline_fit_above_sync_and_priority() {
        let even = [50.0, 55.0, 60.0, 65.0, 70.0];
        let mut lrclib_other_cut = timeline(0.0, false, &even);
        lrclib_other_cut.duration_ms = 160_000;
        type Case = (&'static str, i64, Vec<(Provider, Lyrics)>, Provider);
        let cases: Vec<Case> = vec![
            (
                "offset outlier loses consensus",
                0,
                vec![
                    (Provider::BETTER_LYRICS, timeline(4.0, true, &even)),
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.2, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "drifting outlier loses consensus",
                0,
                vec![
                    (Provider::BETTER_LYRICS, timeline(0.0, true, &[50.0, 56.0, 62.0, 68.0, 74.0])),
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.2, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "timeline past the track end loses",
                0,
                vec![
                    (Provider::BETTER_LYRICS, timeline(0.0, true, &[150.0, 160.0, 170.0, 180.0, 190.0])),
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "lrclib duration for another cut loses",
                0,
                vec![(Provider::LRCLIB, lrclib_other_cut), (Provider::YOUTUBE_MUSIC, timeline(1.0, false, &even))],
                Provider::YOUTUBE_MUSIC,
            ),
            (
                "lyrics for a cut with intro footage lose",
                406,
                vec![
                    (Provider::KUGOU, with_length(timeline(10.0, true, &even), 416.0)),
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "reported length over 1% off loses",
                325,
                vec![
                    (Provider::KUGOU, with_length(timeline(0.0, true, &even), 328.5)),
                    (Provider::LRCLIB, timeline(1.0, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "reported length within 1% is kept",
                325,
                vec![
                    (Provider::KUGOU, with_length(timeline(0.0, true, &even), 328.0)),
                    (Provider::LRCLIB, timeline(1.0, false, &even)),
                ],
                Provider::KUGOU,
            ),
            (
                "matching reported length beats an unknown one",
                0,
                vec![
                    (Provider::BETTER_LYRICS, timeline(0.0, false, &even)),
                    (Provider::LRCLIB, with_length(timeline(1.0, false, &even), 120.0)),
                ],
                Provider::LRCLIB,
            ),
            (
                "late word sync loses to two close line syncs",
                451,
                vec![
                    (Provider::KUGOU, timeline(2.3, true, &even)),
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.53, false, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "provider order decides among agreeing timelines",
                0,
                vec![
                    (Provider::LRCLIB, timeline(0.0, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.1, true, &even)),
                ],
                Provider::LRCLIB,
            ),
            (
                "words timed to their ends win among agreeing timelines",
                0,
                vec![
                    (Provider::KUGOU, timeline(0.0, true, &even)),
                    (Provider::LRCLIB, word_ends(timeline(0.1, true, &even))),
                ],
                Provider::LRCLIB,
            ),
            (
                "words timed to their ends still lose to agreement",
                0,
                vec![
                    (Provider::KUGOU, word_ends(timeline(3.0, true, &even))),
                    (Provider::LRCLIB, timeline(0.0, true, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.1, false, &even)),
                ],
                Provider::LRCLIB,
            ),
        ];
        for (name, seconds, answers, want) in cases {
            assert_eq!(picked(seconds, answers, "").await, want, "{name}");
        }
    }

    #[tokio::test]
    async fn pick_keeps_to_youtube_music_timing_for_the_video_playing() {
        let even = [50.0, 55.0, 60.0, 65.0, 70.0];
        type Case = (&'static str, Vec<(Provider, Lyrics)>, Provider, Provider);
        let cases: Vec<Case> = vec![
            (
                "word sync timed to another master loses",
                vec![
                    (Provider::KUGOU, word_ends(timeline(1.4, true, &even))),
                    (Provider::LRCLIB, timeline(0.8, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.0, false, &even)),
                ],
                Provider::YOUTUBE_MUSIC,
                Provider::KUGOU,
            ),
            (
                "word sync in step wins",
                vec![
                    (Provider::KUGOU, word_ends(timeline(0.3, true, &even))),
                    (Provider::YOUTUBE_MUSIC, timeline(0.0, false, &even)),
                ],
                Provider::KUGOU,
                Provider::KUGOU,
            ),
            (
                "two catalogs agreeing outvote youtube music",
                vec![
                    (Provider::BETTER_LYRICS, timeline(0.0, false, &even)),
                    (Provider::LRCLIB, timeline(0.1, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(5.5, false, &even)),
                ],
                Provider::BETTER_LYRICS,
                Provider::BETTER_LYRICS,
            ),
            (
                "apple's lyrics through two providers don't",
                vec![
                    (Provider::BETTER_LYRICS, timeline(1.4, false, &even)),
                    (Provider::LYRICS_PLUS, timeline(1.4, false, &even)),
                    (Provider::YOUTUBE_MUSIC, timeline(0.0, false, &even)),
                ],
                Provider::YOUTUBE_MUSIC,
                Provider::BETTER_LYRICS,
            ),
        ];
        for (name, answers, want, searched) in cases {
            assert_eq!(picked(0, answers.clone(), "IL_LiGCV82g").await, want, "{name}");
            assert_eq!(picked(0, answers, "").await, searched, "{name}, searched");
        }
    }

    async fn picked(seconds: i64, answers: Vec<(Provider, Lyrics)>, video_id: &str) -> Provider {
        let client = isolate();
        client.set_sync_grace(Duration::from_secs(60));
        let answers: Arc<HashMap<Provider, Lyrics>> = Arc::new(answers.into_iter().collect());
        stub(
            &client,
            Arc::new(move |provider, _| {
                let answer = answers.get(&provider).cloned();
                Box::pin(async move { answer.ok_or(crate::Error::NotFound) })
            }),
        );
        let seconds = if seconds == 0 { 120 } else { seconds };
        let req = Request {
            artist: "DragonForce".into(),
            title: "Fury of the Storm".into(),
            duration: Duration::from_secs(seconds as u64),
            video_id: video_id.into(),
            providers: Some(vec![
                Provider::KUGOU,
                Provider::BETTER_LYRICS,
                Provider::LYRICS_PLUS,
                Provider::LRCLIB,
                Provider::YOUTUBE_MUSIC,
            ]),
            ..Default::default()
        };
        client.lookup(&req).await.unwrap().source
    }
}
