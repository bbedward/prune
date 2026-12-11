//! When to send "now playing" and when a play counts as a scrobble.
//!
//! Pear armed a `setTimeout` for `min(ceil(duration / 2), 240) - elapsedSeconds` whenever the song
//! info changed, so seeking forward could scrobble a track nobody heard. Prune counts *listened*
//! time instead: wall time spent playing, times the playback rate, so pauses, buffering and seeks
//! neither add nor subtract. This is a pure state machine; the plugin feeds it hub events with the
//! instant they arrived, the unix time and the clock rate from then on.

use prune_core::{Track, TrackKind};
use std::sync::Arc;
use std::time::Instant;

/// Last.fm: a track must be longer than 30 s to be scrobbled.
pub const MIN_DURATION: f64 = 30.0;
/// Last.fm: …and played for half its duration or 4 minutes, whichever comes first.
pub const MAX_THRESHOLD: f64 = 240.0;

/// Listened seconds after which a track of `duration` scrobbles; `None` if it never does.
pub fn threshold(duration: Option<f64>) -> Option<f64> {
    match duration {
        Some(d) if d < MIN_DURATION => None,
        // Pear: Math.min(Math.ceil(songDuration / 2), 4 * 60)
        Some(d) => Some((d / 2.0).ceil().min(MAX_THRESHOLD)),
        None => Some(MAX_THRESHOLD),
    }
}

#[derive(Clone, Debug)]
pub enum Input {
    /// A new queue item (or nothing), with the best known duration.
    Track(Option<Arc<Track>>, Option<f64>),
    /// Playing or not (paused, stopped).
    Playing(bool),
    /// A heartbeat: only advances the listened time.
    Tick,
    Seeked(f64),
    Ended,
    Duration(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    NowPlaying(Arc<Track>, Option<f64>),
    /// `started_at`: unix seconds when this play started, which is what both Last.fm and
    /// ListenBrainz want as the listen timestamp.
    Scrobble {
        track: Arc<Track>,
        duration: Option<f64>,
        started_at: u64,
    },
}

#[derive(Clone, Debug)]
struct Play {
    track: Arc<Track>,
    duration: Option<f64>,
    listened: f64,
    started_at: Option<u64>,
    scrobbled: bool,
    ended: bool,
}

#[derive(Debug)]
pub struct Timer {
    /// Pear's `scrobbleOtherMedia`: when off, only songs and official music videos count.
    pub scrobble_other_media: bool,
    cur: Option<Play>,
    playing: bool,
    rate: f64,
    last: Option<Instant>,
}

impl Timer {
    pub fn new(scrobble_other_media: bool) -> Self {
        Self { scrobble_other_media, cur: None, playing: false, rate: 0.0, last: None }
    }

    /// Seconds listened to the current play.
    pub fn listened(&self) -> f64 {
        self.cur.as_ref().map_or(0.0, |p| p.listened)
    }

    fn eligible(&self, t: &Track) -> bool {
        self.scrobble_other_media || t.kind != TrackKind::Episode
    }

    fn advance(&mut self, now: Instant) {
        if let (Some(last), Some(p)) = (self.last, self.cur.as_mut())
            && self.playing
        {
            p.listened += now.saturating_duration_since(last).as_secs_f64() * self.rate.max(0.0);
        }
        self.last = Some(now);
    }

    /// Start a fresh play of `track` (track change or a replay from the top).
    fn begin(&mut self, track: Arc<Track>, duration: Option<f64>, wall: u64, out: &mut Vec<Output>) {
        let started_at = self.playing.then_some(wall);
        let eligible = self.eligible(&track);
        self.cur =
            Some(Play { track: track.clone(), duration, listened: 0.0, started_at, scrobbled: false, ended: false });
        if self.playing && eligible {
            out.push(Output::NowPlaying(track, duration));
        }
    }

    /// Feed one event. `rate` is the playback rate from `now` on (0 while buffering).
    pub fn feed(&mut self, input: Input, now: Instant, wall: u64, rate: f64) -> Vec<Output> {
        self.advance(now);
        self.rate = rate;
        let mut out = Vec::new();
        match input {
            Input::Track(None, _) => self.cur = None,
            Input::Track(Some(t), d) => self.begin(t, d, wall, &mut out),
            Input::Playing(on) => {
                let was = self.playing;
                self.playing = on;
                if on
                    && !was
                    && let Some(p) = self.cur.as_mut()
                {
                    p.started_at.get_or_insert(wall);
                    let (t, d) = (p.track.clone(), p.duration);
                    // Pear re-sends "now playing" on every resume.
                    if self.eligible(&t) {
                        out.push(Output::NowPlaying(t, d));
                    }
                }
            }
            Input::Tick => {}
            Input::Seeked(pos) => {
                // Back to the top after the track ended or was already scrobbled: a replay
                // (repeat-one, or the user starting it over), which counts again.
                if pos < 1.0
                    && let Some(p) = self.cur.as_ref().filter(|p| p.ended || p.scrobbled)
                {
                    let (t, d) = (p.track.clone(), p.duration);
                    self.begin(t, d, wall, &mut out);
                }
            }
            Input::Ended => {
                if let Some(p) = self.cur.as_mut() {
                    p.ended = true;
                }
            }
            Input::Duration(d) => {
                if let Some(p) = self.cur.as_mut() {
                    p.duration = Some(d);
                }
            }
        }
        self.check(&mut out);
        out
    }

    fn check(&mut self, out: &mut Vec<Output>) {
        let eligible = self.cur.as_ref().is_some_and(|p| self.eligible(&p.track));
        let Some(p) = self.cur.as_mut() else { return };
        if p.scrobbled || !eligible {
            return;
        }
        let Some(th) = threshold(p.duration) else { return };
        if p.listened + 1e-6 >= th {
            p.scrobbled = true;
            out.push(Output::Scrobble {
                track: p.track.clone(),
                duration: p.duration,
                started_at: p.started_at.unwrap_or(0),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Sim {
        timer: Timer,
        t0: Instant,
        secs: f64,
        out: Vec<Output>,
    }

    impl Sim {
        fn new() -> Self {
            Self { timer: Timer::new(true), t0: Instant::now(), secs: 0.0, out: Vec::new() }
        }
        fn at(&mut self, secs: f64, input: Input, rate: f64) {
            self.secs = secs;
            let now = self.t0 + Duration::from_secs_f64(secs);
            let o = self.timer.feed(input, now, 1_000_000 + secs as u64, rate);
            self.out.extend(o);
        }
        /// Ticks every 250 ms from the current time to `until`.
        fn play_until(&mut self, until: f64, rate: f64) {
            let mut s = self.secs;
            while s < until {
                s = (s + 0.25).min(until);
                self.at(s, Input::Tick, rate);
            }
        }
        fn scrobbles(&self) -> Vec<u64> {
            self.out
                .iter()
                .filter_map(|o| match o {
                    Output::Scrobble { started_at, .. } => Some(*started_at),
                    _ => None,
                })
                .collect()
        }
        fn now_playings(&self) -> usize {
            self.out.iter().filter(|o| matches!(o, Output::NowPlaying(..))).count()
        }
    }

    fn track(d: f64) -> (Option<Arc<Track>>, Option<f64>) {
        let mut t = Track::new("id", "T");
        t.duration = Some(d);
        (Some(Arc::new(t)), Some(d))
    }

    #[test]
    fn thresholds() {
        assert_eq!(threshold(Some(20.0)), None);
        assert_eq!(threshold(Some(29.9)), None);
        assert_eq!(threshold(Some(30.0)), Some(15.0));
        assert_eq!(threshold(Some(181.0)), Some(91.0));
        assert_eq!(threshold(Some(479.0)), Some(240.0));
        assert_eq!(threshold(Some(3600.0)), Some(240.0));
        assert_eq!(threshold(None), Some(240.0));
    }

    #[test]
    fn half_of_short_track() {
        let mut s = Sim::new();
        let (t, d) = track(200.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        assert_eq!(s.now_playings(), 1);
        s.play_until(99.5, 1.0);
        assert!(s.scrobbles().is_empty());
        s.play_until(100.0, 1.0);
        assert_eq!(s.scrobbles(), vec![1_000_000]);
        s.play_until(200.0, 1.0);
        assert_eq!(s.scrobbles().len(), 1, "scrobbles once");
    }

    #[test]
    fn four_minutes_of_long_track() {
        let mut s = Sim::new();
        let (t, d) = track(600.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.at(5.0, Input::Track(t, d), 1.0);
        s.play_until(244.0, 1.0);
        assert!(s.scrobbles().is_empty());
        s.play_until(245.0, 1.0);
        assert_eq!(s.scrobbles(), vec![1_000_005]);
    }

    #[test]
    fn pauses_do_not_count() {
        let mut s = Sim::new();
        let (t, d) = track(100.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(40.0, 1.0);
        s.at(40.0, Input::Playing(false), 0.0);
        s.at(500.0, Input::Tick, 0.0);
        assert!(s.scrobbles().is_empty());
        s.at(500.0, Input::Playing(true), 1.0);
        assert_eq!(s.now_playings(), 2, "now playing again on resume, as Pear does");
        s.play_until(509.0, 1.0);
        assert!(s.scrobbles().is_empty());
        s.play_until(510.0, 1.0);
        assert_eq!(s.scrobbles(), vec![1_000_000], "timestamp is when listening started");
    }

    #[test]
    fn buffering_rate_zero_does_not_count() {
        let mut s = Sim::new();
        let (t, d) = track(100.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 0.0);
        s.play_until(100.0, 0.0);
        assert!(s.scrobbles().is_empty());
        s.play_until(151.0, 1.0);
        assert_eq!(s.scrobbles().len(), 1);
    }

    #[test]
    fn seeks_are_ignored() {
        let mut s = Sim::new();
        let (t, d) = track(300.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(10.0, 1.0);
        // Jumping near the end doesn't make it heard.
        s.at(10.0, Input::Seeked(290.0), 1.0);
        s.play_until(20.0, 1.0);
        assert!(s.scrobbles().is_empty());
        // Seeking back doesn't take listened time away.
        s.at(20.0, Input::Seeked(5.0), 1.0);
        s.play_until(150.0, 1.0);
        assert_eq!(s.scrobbles().len(), 1);
    }

    #[test]
    fn faster_playback_counts_audio_time() {
        let mut s = Sim::new();
        let (t, d) = track(200.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 2.0);
        s.play_until(50.0, 2.0);
        assert_eq!(s.scrobbles().len(), 1);
    }

    #[test]
    fn short_tracks_never_scrobble() {
        let mut s = Sim::new();
        let (t, d) = track(25.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(25.0, 1.0);
        assert!(s.scrobbles().is_empty());
        assert_eq!(s.now_playings(), 1);
    }

    #[test]
    fn duration_learned_later() {
        let mut s = Sim::new();
        let t = Some(Arc::new(Track::new("x", "X")));
        s.at(0.0, Input::Track(t, None), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(5.0, 1.0);
        s.at(5.0, Input::Duration(60.0), 1.0);
        s.play_until(30.0, 1.0);
        assert_eq!(s.scrobbles().len(), 1);
    }

    #[test]
    fn repeat_one_replays_scrobble_again() {
        let mut s = Sim::new();
        let (t, d) = track(60.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(60.0, 1.0);
        s.at(60.0, Input::Ended, 1.0);
        s.at(60.0, Input::Seeked(0.0), 1.0);
        assert_eq!(s.now_playings(), 2);
        s.play_until(120.0, 1.0);
        assert_eq!(s.scrobbles(), vec![1_000_000, 1_000_060]);
    }

    #[test]
    fn early_seek_to_start_is_not_a_replay() {
        let mut s = Sim::new();
        let (t, d) = track(100.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(20.0, 1.0);
        s.at(20.0, Input::Seeked(0.0), 1.0);
        s.play_until(50.0, 1.0);
        assert_eq!(s.scrobbles().len(), 1, "20 + 30 s listened ≥ 50");
        assert_eq!(s.now_playings(), 1);
    }

    #[test]
    fn track_change_resets() {
        let mut s = Sim::new();
        let (t, d) = track(100.0);
        s.at(0.0, Input::Track(t, d), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(40.0, 1.0);
        let (t2, d2) = track(100.0);
        s.at(40.0, Input::Track(t2, d2), 1.0);
        assert_eq!(s.now_playings(), 2);
        s.play_until(80.0, 1.0);
        assert!(s.scrobbles().is_empty());
        s.play_until(90.0, 1.0);
        assert_eq!(s.scrobbles(), vec![1_000_040]);
    }

    #[test]
    fn other_media_off_skips_episodes() {
        let mut s = Sim::new();
        s.timer.scrobble_other_media = false;
        let mut t = Track::new("p", "Podcast");
        t.kind = TrackKind::Episode;
        s.at(0.0, Input::Track(Some(Arc::new(t)), Some(100.0)), 0.0);
        s.at(0.0, Input::Playing(true), 1.0);
        s.play_until(100.0, 1.0);
        assert!(s.out.is_empty());
    }
}
