//! The lyrics view's model, ported from dux-connect's `LyricsModel.js` and
//! `LyricsController.prepareLines`: lines grouped with their backing vocals, voices assigned a
//! side and a colour, break items for long gaps, rows wrapped by measuring, and the sweep edge.
//! Pure and measurement-agnostic (a `measure` closure gives text advances), so it is tested
//! without a renderer.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Line, Voice, VoiceType};

use super::metrics;

/// One timed word of a part, with its end filled in (`e == t` when the source had none).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cue {
    pub t: f64,
    pub e: f64,
    pub x: String,
}

/// One voice of a line: a lead, or a backing vocal (`background`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub t: f64,
    /// Can be infinite: the last line of a track without a known length.
    pub e: f64,
    pub x: String,
    pub w: Vec<Cue>,
    pub voice: String,
    pub background: bool,
    pub group: i32,
    /// Which singer (0 for a single voice), indexing the accent colours.
    pub voice_index: usize,
    /// A group voice in a duet: sung in the mixed group accent.
    pub chorus: bool,
    /// -1 left, 0 centred, 1 right. Duet singers alternate sides.
    pub side: i8,
    pub voice_name: String,
}

/// A line as the view shows it: a lead and the backing vocals timed with it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub t: f64,
    pub e: f64,
    pub parts: Vec<Part>,
    /// The parts' text joined by newlines (accessibility).
    pub x: String,
    /// Seconds the move into the centre takes, paced to the song.
    pub mv: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Prepared {
    pub lines: Vec<Group>,
    /// Every time something on screen changes: part starts and ends and word starts.
    pub cue_times: Vec<f64>,
}

fn words_for(line: &Line) -> Vec<Cue> {
    if line.words.iter().any(|w| !w.start.is_finite() || w.start < line.start) {
        return Vec::new();
    }
    let joined: String = line.words.iter().map(|w| w.text.as_str()).collect();
    if joined != line.text {
        return Vec::new();
    }
    line.words
        .iter()
        .map(|w| Cue {
            t: w.start,
            e: if w.end.is_finite() && w.end > w.start { w.end } else { w.start },
            x: w.text.clone(),
        })
        .collect()
}

/// `LyricsController.prepareLines`: `duration` is the track length in whole seconds (0 unknown).
pub(crate) fn prepare_lines(source: &[Line], voices: &BTreeMap<String, Voice>, duration: f64) -> Prepared {
    let mut parts: Vec<Part> = source
        .iter()
        .filter(|line| line.start.is_finite() && line.start >= 0.0)
        .map(|line| Part {
            t: line.start,
            e: if line.end.is_finite() && line.end > line.start { line.end } else { 0.0 },
            x: line.text.clone(),
            w: words_for(line),
            voice: line.voice.clone(),
            background: line.background,
            group: line.group.max(0),
            voice_index: 0,
            chorus: false,
            side: 0,
            voice_name: String::new(),
        })
        .collect();
    parts.sort_by(|a, b| a.t.total_cmp(&b.t));

    let is_group = |voice: &str| voices.get(voice).and_then(|v| v.kind) == Some(VoiceType::Group);
    let mut singers: Vec<String> = Vec::new();
    for part in &parts {
        if !part.voice.is_empty() && !part.background && !is_group(&part.voice) && !singers.contains(&part.voice) {
            singers.push(part.voice.clone());
        }
    }

    // Per lane (voice + background), the start of the next part and what came after it.
    let mut next_starts: BTreeMap<(String, bool), (f64, f64)> = BTreeMap::new();
    let mut events: BTreeSet<OrdF64> = BTreeSet::new();
    for part in parts.iter_mut().rev() {
        let lane = (part.voice.clone(), part.background);
        let following = next_starts.get(&lane).copied();
        let next = match following {
            Some((t, next)) if t == part.t => next,
            Some((t, _)) => t,
            None => f64::INFINITY,
        };
        let mut cues = part.w.clone();
        cues.sort_by(|a, b| a.t.total_cmp(&b.t));
        let last = cues.last();
        if part.e <= part.t {
            let track_end = if duration > part.t { duration } else { f64::INFINITY };
            part.e = match last {
                Some(last) if last.e > last.t => cues.iter().map(|w| w.e).fold(f64::NEG_INFINITY, f64::max),
                _ if next > part.t => next.min(track_end),
                _ => track_end,
            };
        }
        if let Some(last) = last
            && part.e <= last.t
        {
            part.e = if next > last.t { next } else { f64::INFINITY };
        }
        if next > part.t {
            part.e = part.e.min(next);
        }
        next_starts.insert(lane, (part.t, next));

        let voice = voices.get(&part.voice);
        let singer = singers.iter().position(|s| *s == part.voice);
        part.voice_index = singer.unwrap_or(0);
        part.chorus = singers.len() > 1 && singer.is_none() && voice.and_then(|v| v.kind) == Some(VoiceType::Group);
        part.side = match singer {
            Some(i) if singers.len() > 1 => {
                if i % 2 == 0 {
                    -1
                } else {
                    1
                }
            }
            _ => 0,
        };
        part.voice_name = voice.map(|v| v.name.clone()).unwrap_or_default();
        events.insert(OrdF64(part.t));
        if part.e.is_finite() {
            events.insert(OrdF64(part.e));
        }
        for word in &cues {
            events.insert(OrdF64(word.t));
        }
    }

    // Lines split from one source line share a group, others group by start time.
    let mut order: Vec<GroupKey> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    for part in parts {
        let key = if part.group != 0 { GroupKey::Group(part.group) } else { GroupKey::Time(OrdF64(part.t)) };
        let index = match order.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                order.push(key);
                groups.push(Group { t: part.t, e: part.e, parts: Vec::new(), x: String::new(), mv: 0.0 });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        group.t = group.t.min(part.t);
        group.e = group.e.max(part.e);
        group.parts.push(part);
    }
    groups.sort_by(|a, b| a.t.total_cmp(&b.t));
    let mut previous: Option<f64> = None;
    for group in &mut groups {
        group.parts.sort_by(|a, b| (a.background as u8).cmp(&(b.background as u8)).then(a.t.total_cmp(&b.t)));
        group.x = group.parts.iter().map(|p| p.x.as_str()).collect::<Vec<_>>().join("\n");
        let since = previous.map_or(f64::INFINITY, |p| group.t - p);
        group.mv = (since * metrics::MOVE_SHARE).clamp(metrics::MOVE_MIN, metrics::MOVE_MAX);
        previous = Some(group.t);
    }
    Prepared { lines: groups, cue_times: events.into_iter().map(|t| t.0).collect() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct OrdF64(f64);
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GroupKey {
    Group(i32),
    Time(OrdF64),
}

/// The last index whose `t` is at or before `at`, -1 when none (binary search).
pub(crate) fn index_for(at: f64, times: impl Fn(usize) -> f64, len: usize) -> isize {
    let (mut low, mut high, mut found) = (0isize, len as isize - 1, -1isize);
    while low <= high {
        let mid = (low + high) / 2;
        if times(mid as usize) <= at {
            found = mid;
            low = mid + 1;
        } else {
            high = mid - 1;
        }
    }
    found
}

/// A row of the transcript: a line, an instrumental break before one, or a line of plain lyrics.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ItemKind {
    Line,
    Break,
    Plain(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub kind: ItemKind,
    /// Index into the prepared lines (or the plain lines).
    pub line: usize,
    pub t: f64,
    pub e: f64,
    pub mv: f64,
}

impl Item {
    pub fn is_break(&self) -> bool {
        self.kind == ItemKind::Break
    }
}

/// `LyricsModel.buildItems`: a break item wherever the gap since the previous line's end exceeds
/// `break_gap` seconds, including the intro.
pub(crate) fn build_items(lines: &[Group], break_gap: f64) -> Vec<Item> {
    let mut items = Vec::new();
    let mut previous_end = 0.0f64;
    for (i, line) in lines.iter().enumerate() {
        if line.t - previous_end > break_gap {
            items.push(Item { kind: ItemKind::Break, line: i, t: previous_end, e: line.t, mv: line.mv });
        }
        items.push(Item { kind: ItemKind::Line, line: i, t: line.t, e: line.e, mv: line.mv });
        if line.e.is_finite() {
            previous_end = previous_end.max(line.e);
        }
    }
    items
}

pub(crate) fn plain_items(lines: &[String]) -> Vec<Item> {
    lines
        .iter()
        .enumerate()
        .map(|(i, text)| Item { kind: ItemKind::Plain(text.clone()), line: i, t: 0.0, e: 0.0, mv: metrics::MOVE_MIN })
        .collect()
}

/// `LyricsModel.centreItem`: the item to keep centred at `at`, running ahead to `follow_index`
/// as the next line's lead-in starts.
pub(crate) fn centre_item(items: &[Item], at: f64, follow_index: isize) -> usize {
    let mut centre = 0;
    for (i, item) in items.iter().enumerate() {
        if item.t > at && (item.line as isize) > follow_index {
            break;
        }
        if item.t <= at || (item.kind == ItemKind::Line && (item.line as isize) <= follow_index) {
            centre = i;
        }
    }
    centre
}

/// A word's characters within its part's text and the time it is sung over.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
    pub t: f64,
    pub e: f64,
}

/// `LyricsModel.cueSpans`: each cue ends at the part's end, the next later cue, or its own end.
pub(crate) fn cue_spans(part: &Part) -> Vec<Span> {
    let mut by_time: Vec<f64> = part.w.iter().map(|c| c.t).collect();
    by_time.sort_by(f64::total_cmp);
    let mut spans = Vec::with_capacity(part.w.len());
    let mut offset = 0;
    for cue in &part.w {
        let next = by_time.iter().copied().find(|t| *t > cue.t).unwrap_or(f64::INFINITY);
        let own = if cue.e > cue.t { cue.e } else { f64::INFINITY };
        spans.push(Span { start: offset, end: offset + cue.x.len(), t: cue.t, e: part.e.min(next).min(own) });
        offset += cue.x.len();
    }
    spans
}

/// The stretch of one wrapped row a span covers, in points from the row's start, and the time
/// the sweep crosses it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment {
    pub x0: f32,
    pub x1: f32,
    pub t: f64,
    pub e: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowLayout {
    pub text: String,
    pub width: f32,
    pub segments: Vec<Segment>,
}

/// Byte offsets of the characters of `text` (plus its length), so rows cut on characters.
fn boundaries(text: &str) -> Vec<usize> {
    text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).collect()
}

/// `LyricsModel.layoutRows`: words fill a row while they fit `max_width`; a word wider than a row
/// is cut between characters. Text without spaces (CJK) breaks between its cues.
pub(crate) fn layout_rows(text: &str, spans: &[Span], max_width: f32, measure: &dyn Fn(&str) -> f32) -> Vec<RowLayout> {
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    if text.trim().chars().any(char::is_whitespace) {
        let mut start = None;
        for (i, c) in text.char_indices() {
            match (c.is_whitespace(), start) {
                (false, None) => start = Some(i),
                (true, Some(s)) => {
                    tokens.push((s, i));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            tokens.push((s, text.len()));
        }
    } else if !spans.is_empty() {
        tokens.extend(spans.iter().map(|s| (s.start, s.end)));
    } else {
        tokens.push((0, text.len()));
    }
    let bounds = boundaries(text);
    let next_char = |i: usize| bounds.iter().copied().find(|b| *b > i).unwrap_or(text.len());
    let slice = |a: usize, b: usize| text.get(a..b).unwrap_or("");
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut row: Option<(usize, usize)> = None;
    for (start, end) in tokens {
        if let Some((row_start, _)) = row
            && measure(slice(row_start, end)) <= max_width
        {
            row = Some((row_start, end));
            continue;
        }
        if let Some(r) = row {
            rows.push(r);
        }
        let mut current = (start, end);
        while next_char(current.0) < current.1 && measure(slice(current.0, current.1)) > max_width {
            let mut cut = next_char(current.0);
            while next_char(cut) < current.1 && measure(slice(current.0, next_char(cut))) <= max_width {
                cut = next_char(cut);
            }
            rows.push((current.0, cut));
            current = (cut, current.1);
        }
        row = Some(current);
    }
    if let Some(r) = row {
        rows.push(r);
    }
    rows.into_iter()
        .map(|(start, end)| {
            let row_text = slice(start, end).to_string();
            RowLayout {
                width: measure(&row_text),
                segments: row_segments(text, (start, end), spans, measure),
                text: row_text,
            }
        })
        .collect()
}

fn row_segments(text: &str, range: (usize, usize), spans: &[Span], measure: &dyn Fn(&str) -> f32) -> Vec<Segment> {
    let slice = |a: usize, b: usize| text.get(a..b).unwrap_or("");
    let mut segments = Vec::new();
    for span in spans {
        let from = span.start.max(range.0);
        let to = span.end.min(range.1);
        if from >= to {
            continue;
        }
        let length = (span.end - span.start).max(1) as f64;
        let duration = if span.e.is_finite() { span.e - span.t } else { 0.0 };
        segments.push(Segment {
            x0: measure(slice(range.0, from)),
            x1: measure(slice(range.0, to)),
            t: span.t + duration * (from - span.start) as f64 / length,
            e: span.t + duration * (to - span.start) as f64 / length,
        });
    }
    segments
}

/// One part wrapped into rows of one font.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PartLayout {
    pub rows: Vec<RowLayout>,
    pub row_height: f32,
    pub background: bool,
    /// From the top of the line's first part.
    pub y: f32,
}

/// `LyricsModel.partLayouts`: lead parts in the lead font, backing vocals in the smaller one.
pub(crate) fn part_layouts(
    parts: &[Part],
    width: f32,
    lead: (&dyn Fn(&str) -> f32, f32),
    background: (&dyn Fn(&str) -> f32, f32),
    gap: f32,
) -> Vec<PartLayout> {
    let mut y = 0.0;
    parts
        .iter()
        .map(|part| {
            let (measure, line_height) = if part.background { background } else { lead };
            let text = if part.x.is_empty() { "\u{a0}" } else { part.x.as_str() };
            let rows = layout_rows(text, &cue_spans(part), width, measure);
            let row_height = line_height.ceil();
            let layout = PartLayout { rows, row_height, background: part.background, y };
            y += layout.rows.len() as f32 * row_height + gap;
            layout
        })
        .collect()
}

pub(crate) fn layouts_height(layouts: &[PartLayout], gap: f32) -> f32 {
    layouts.iter().map(|l| l.rows.len() as f32 * l.row_height).sum::<f32>() + (layouts.len().max(1) - 1) as f32 * gap
}

/// `LyricsModel.fillEdge`: how far the sweep has reached at `at`, in points. A segment that starts
/// a row sweeps in from `-lead`, so its soft edge enters from outside the row.
pub(crate) fn fill_edge(segments: &[Segment], at: f64, sweep: bool, lead: f32) -> f32 {
    let mut edge = -lead;
    for segment in segments {
        if segment.t > at {
            continue;
        }
        let progress = if sweep && segment.e > segment.t {
            ((at - segment.t) / (segment.e - segment.t)).min(1.0) as f32
        } else {
            1.0
        };
        let from = if segment.x0 > 0.0 { segment.x0 } else { -lead };
        edge = edge.max(from + (segment.x1 - from) * progress);
    }
    edge
}

/// `LyricsModel.smoothEdge`: the sweep averaged over a short window with triangular weights, so it
/// glides through short syllables instead of flicking across them.
pub(crate) fn smooth_edge(segments: &[Segment], at: f64, lead: f32, window: f64) -> f32 {
    const TAPS: usize = 7;
    let (mut edge, mut total) = (0.0f32, 0.0f32);
    for i in 0..TAPS {
        let weight = (i + 1).min(TAPS - i) as f32;
        edge += weight * fill_edge(segments, at + window * (i as f64 / (TAPS - 1) as f64 - 0.5), true, lead);
        total += weight;
    }
    edge / total
}

/// `LyricsModel.isRtl`: the first strong character decides.
pub(crate) fn is_rtl(text: &str) -> bool {
    for c in text.encode_utf16() {
        let c = c as u32;
        if (0x0590..=0x08FF).contains(&c) || (0xFB1D..=0xFDFF).contains(&c) || (0xFE70..=0xFEFF).contains(&c) {
            return true;
        }
        if (0x41..=0x5A).contains(&c)
            || (0x61..=0x7A).contains(&c)
            || (0xC0..=0x58F).contains(&c)
            || (0x900..=0x1FFF).contains(&c)
            || (0x2E80..=0xA4CF).contains(&c)
            || (0xAC00..=0xD7AF).contains(&c)
        {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn mono(text: &str) -> f32 {
        text.chars().count() as f32 * 10.0
    }

    fn line(t: f64, e: f64, x: &str) -> Line {
        Line { start: t, end: e, text: x.into(), ..Default::default() }
    }

    fn worded(t: f64, words: &[(f64, f64, &str)]) -> Line {
        let words: Vec<Word> = words.iter().map(|(t, e, x)| Word { start: *t, end: *e, text: (*x).into() }).collect();
        Line { start: t, end: 0.0, text: words.iter().map(|w| w.text.as_str()).collect(), words, ..Default::default() }
    }

    #[test]
    fn ends_fill_from_words_next_line_and_track_end() {
        let lines = vec![
            worded(1.0, &[(1.0, 1.5, "Hello "), (1.5, 2.0, "world")]),
            line(3.0, 0.0, "Second"),
            line(5.0, 0.0, "Last"),
        ];
        let prepared = prepare_lines(&lines, &BTreeMap::new(), 9.0);
        let ends: Vec<f64> = prepared.lines.iter().map(|g| g.e).collect();
        assert_eq!(ends, vec![2.0, 5.0, 9.0]);
        assert_eq!(prepared.cue_times, vec![1.0, 1.5, 2.0, 3.0, 5.0, 9.0]);
        let unknown = prepare_lines(&lines[2..], &BTreeMap::new(), 0.0);
        assert!(unknown.lines[0].e.is_infinite());
    }

    #[test]
    fn mismatched_words_drop_to_line_timing() {
        let mut l = worded(1.0, &[(1.0, 1.5, "Hello "), (1.5, 2.0, "world")]);
        l.text = "Hello there".into();
        assert!(prepare_lines(&[l], &BTreeMap::new(), 0.0).lines[0].parts[0].w.is_empty());
        let mut early = worded(1.0, &[(0.5, 1.5, "Hello")]);
        early.text = "Hello".into();
        assert!(prepare_lines(&[early], &BTreeMap::new(), 0.0).lines[0].parts[0].w.is_empty());
    }

    #[test]
    fn backing_vocals_group_with_their_lead_and_duets_alternate_sides() {
        let mut voices = BTreeMap::new();
        voices.insert("a".to_string(), Voice { name: "A".into(), kind: Some(VoiceType::Person) });
        voices.insert("b".to_string(), Voice { name: "B".into(), kind: Some(VoiceType::Person) });
        voices.insert("c".to_string(), Voice { name: "All".into(), kind: Some(VoiceType::Group) });
        let mut lead = line(1.0, 4.0, "Lead");
        lead.voice = "a".into();
        lead.group = 1;
        let mut echo = line(2.0, 5.0, "Echo");
        echo.voice = "a".into();
        echo.background = true;
        echo.group = 1;
        let mut reply = line(6.0, 8.0, "Reply");
        reply.voice = "b".into();
        let mut all = line(9.0, 10.0, "Together");
        all.voice = "c".into();
        let prepared = prepare_lines(&[echo, lead, reply, all], &voices, 0.0);
        assert_eq!(prepared.lines.len(), 3);
        let first = &prepared.lines[0];
        assert_eq!(first.parts.iter().map(|p| p.x.as_str()).collect::<Vec<_>>(), vec!["Lead", "Echo"]);
        assert_eq!(first.x, "Lead\nEcho");
        assert_eq!((first.t, first.e), (1.0, 5.0));
        assert_eq!(first.parts[0].side, -1);
        assert_eq!(prepared.lines[1].parts[0].side, 1);
        assert_eq!(prepared.lines[1].parts[0].voice_index, 1);
        assert!(prepared.lines[2].parts[0].chorus);
        assert_eq!(prepared.lines[2].parts[0].side, 0);
    }

    #[test]
    fn moves_pace_to_the_song() {
        let lines = vec![line(1.0, 0.0, "a"), line(2.0, 0.0, "b"), line(10.0, 0.0, "c")];
        let mvs: Vec<f64> = prepare_lines(&lines, &BTreeMap::new(), 0.0).lines.iter().map(|g| g.mv).collect();
        assert_eq!(mvs, vec![1.0, 0.4, 1.0]);
    }

    #[test]
    fn breaks_fill_long_gaps_and_the_intro() {
        let lines = prepare_lines(
            &[line(10.0, 12.0, "a"), line(13.0, 14.0, "b"), line(30.0, 31.0, "c")],
            &BTreeMap::new(),
            0.0,
        )
        .lines;
        let items = build_items(&lines, 5.0);
        let kinds: Vec<(bool, f64, f64)> = items.iter().map(|i| (i.is_break(), i.t, i.e)).collect();
        assert_eq!(
            kinds,
            vec![(true, 0.0, 10.0), (false, 10.0, 12.0), (false, 13.0, 14.0), (true, 14.0, 30.0), (false, 30.0, 31.0)]
        );
        assert_eq!(centre_item(&items, 5.0, -1), 0);
        assert_eq!(centre_item(&items, 10.5, 0), 1);
        assert_eq!(centre_item(&items, 12.8, 1), 2, "the lead-in runs ahead to the next line");
        assert_eq!(centre_item(&items, 20.0, 1), 3);
    }

    #[test]
    fn rows_wrap_on_words_and_cut_long_words() {
        let rows = layout_rows("Like the legend of the Phoenix", &[], 120.0, &mono);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["Like the", "legend of", "the Phoenix"]);
        let rows = layout_rows("Supercalifragilistic", &[], 50.0, &mono);
        assert_eq!(rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["Super", "calif", "ragil", "istic"]);
    }

    #[test]
    fn segments_split_across_rows_in_proportion() {
        let part = prepare_lines(&[worded(0.0, &[(0.0, 1.0, "aa "), (1.0, 3.0, "bbbb")])], &BTreeMap::new(), 0.0)
            .lines
            .remove(0)
            .parts
            .remove(0);
        let spans = cue_spans(&part);
        assert_eq!(spans, vec![Span { start: 0, end: 3, t: 0.0, e: 1.0 }, Span { start: 3, end: 7, t: 1.0, e: 3.0 }]);
        let rows = layout_rows(&part.x, &spans, 50.0, &mono);
        assert_eq!(rows[0].text, "aa");
        assert_eq!(rows[0].segments, vec![Segment { x0: 0.0, x1: 20.0, t: 0.0, e: 2.0 / 3.0 }]);
        assert_eq!(rows[1].segments, vec![Segment { x0: 0.0, x1: 40.0, t: 1.0, e: 3.0 }]);
    }

    #[test]
    fn the_edge_sweeps_in_from_outside_and_smooths() {
        let segments =
            [Segment { x0: 0.0, x1: 100.0, t: 1.0, e: 2.0 }, Segment { x0: 100.0, x1: 200.0, t: 2.0, e: 3.0 }];
        assert_eq!(fill_edge(&segments, 0.5, true, 20.0), -20.0);
        assert_eq!(fill_edge(&segments, 1.5, true, 20.0), 40.0);
        assert_eq!(fill_edge(&segments, 2.5, true, 20.0), 150.0);
        assert_eq!(fill_edge(&segments, 2.5, false, 20.0), 200.0);
        assert_eq!(fill_edge(&segments, f64::INFINITY, true, 20.0), 200.0);
        let smooth = smooth_edge(&segments, 2.0, 20.0, 0.24);
        assert!((smooth - 100.0).abs() < 1.0, "{smooth}");
    }

    #[test]
    fn rtl_follows_the_first_strong_character() {
        assert!(is_rtl("123 שלום"));
        assert!(!is_rtl("hello שלום"));
        assert!(!is_rtl("夢ならば"));
    }
}
