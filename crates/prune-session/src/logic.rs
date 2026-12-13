//! Platform-independent rules shared by MPRIS, Now Playing and SMTC: µs conversions, track ids,
//! metadata, which player events change what, and how remote requests become commands.

use prune_core::{
    Command, PlaybackStatus, PlayerEvent, PlayerSnapshot, QueueSource, RepeatMode, SEEK_DRIFT_THRESHOLD, Track,
};
use std::path::Path;
use std::time::{Duration, Instant};

/// MPRIS `mpris:trackid` when nothing is loaded (the one `/org/mpris` path the spec allows).
pub const NO_TRACK_PATH: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";
/// Our track ids live outside `/org/mpris`, which the spec reserves.
const TRACK_PATH_PREFIX: &str = "/org/prune/track/";
/// MPRIS `MinimumRate` / `MaximumRate`; rates outside are ignored as the spec asks.
pub const MIN_RATE: f64 = 0.25;
pub const MAX_RATE: f64 = 4.0;
/// Seconds for macOS skip forward/backward and similar "jump" buttons.
pub const SKIP_INTERVAL: f64 = 10.0;
/// Edge length of the cover art we ask YouTube for.
pub const ART_SIZE: u32 = 544;
/// How long a value a client just wrote is reported before the player's own event confirms it.
pub const PENDING_TTL: Duration = Duration::from_millis(1500);

pub fn secs_to_us(secs: f64) -> i64 {
    if secs.is_finite() { (secs * 1e6).round() as i64 } else { 0 }
}

/// Keeps fractional seconds (Pear rounded to whole seconds, pear-desktop#4768).
pub fn us_to_secs(us: i64) -> f64 {
    us as f64 / 1e6
}

/// An object path for a video id. Bytes outside `[A-Za-z0-9]` become `_xx` (hex), so the
/// mapping is lossless (`-` and `_` both occur in video ids).
pub fn track_object_path(id: &str) -> String {
    let mut s = String::with_capacity(TRACK_PATH_PREFIX.len() + id.len() * 2);
    s.push_str(TRACK_PATH_PREFIX);
    if id.is_empty() {
        s.push('_');
    }
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() {
            s.push(b as char);
        } else {
            s.push_str(&format!("_{b:02x}"));
        }
    }
    s
}

#[cfg(test)]
pub fn current_track_path(snap: &PlayerSnapshot) -> String {
    snap.track.as_ref().map_or_else(|| NO_TRACK_PATH.to_owned(), |t| track_object_path(&t.id))
}

/// Seconds into the track at `when`, extrapolated from the clock (frozen while paused) and kept
/// within the track.
pub fn position_secs(snap: &PlayerSnapshot, when: Instant) -> f64 {
    if snap.track.is_none() {
        return 0.0;
    }
    let pos = snap.clock.at_instant(when);
    match snap.duration() {
        Some(d) if d > 0.0 => pos.min(d),
        _ => pos,
    }
}

/// Where an MPRIS client puts playback: the `Position` it last read, advanced at `Rate` while
/// `PlaybackStatus` is Playing. Clients re-read `Position` only on track, status and `Seeked`
/// changes, so while the audio clock stands still in Playing (loading, buffering) they run ahead
/// until a `Seeked` corrects them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClientClock {
    pub position: f64,
    pub at: Instant,
    pub rate: f64,
}

impl ClientClock {
    /// What a client reads at `when`.
    pub fn read(snap: &PlayerSnapshot, when: Instant) -> Self {
        let rate = if snap.status == PlaybackStatus::Playing { f32_to_f64(snap.rate) } else { 0.0 };
        Self { position: position_secs(snap, when), at: when, rate }
    }

    /// Whether the client is more than [`SEEK_DRIFT_THRESHOLD`] off where playback really is.
    pub fn drifted(&self, snap: &PlayerSnapshot, when: Instant) -> bool {
        let guess = self.position + when.saturating_duration_since(self.at).as_secs_f64() * self.rate;
        let guess = match snap.duration() {
            Some(d) if d > 0.0 => guess.min(d),
            _ => guess,
        };
        (position_secs(snap, when) - guess).abs() > SEEK_DRIFT_THRESHOLD
    }
}

/// MPRIS `Position`, computed when a client asks.
pub fn position_us(snap: &PlayerSnapshot, when: Instant) -> i64 {
    secs_to_us(position_secs(snap, when))
}

/// The f32 the snapshot keeps, widened to the f64 a person would have typed: 0.39f32 reads back
/// as 0.39, not 0.38999998569 (pear-desktop#4672).
pub fn f32_to_f64(v: f32) -> f64 {
    format!("{v}").parse().unwrap_or(v as f64)
}

pub fn volume_to_mpris(snap: &PlayerSnapshot) -> f64 {
    if snap.muted { 0.0 } else { f32_to_f64(snap.volume) }
}

/// Commands for an MPRIS `Volume` write: clamped to 0..=1, and unmuting when a client raises
/// the volume of a muted player.
pub fn volume_commands(v: f64, muted: bool) -> Vec<Command> {
    if !v.is_finite() {
        return Vec::new();
    }
    let v = v.clamp(0.0, 1.0);
    let mut cmds = vec![Command::SetVolume(v as f32)];
    if muted && v > 0.0 {
        cmds.push(Command::SetMuted(false));
    }
    cmds
}

/// MPRIS `Rate` write: 0 means pause, out-of-range values are ignored.
pub fn rate_command(rate: f64) -> Option<Command> {
    if !rate.is_finite() {
        return None;
    }
    if rate <= 0.0 {
        return Some(Command::Pause);
    }
    (MIN_RATE..=MAX_RATE).contains(&rate).then_some(Command::SetRate(rate as f32))
}

pub fn loop_status_to_repeat(s: &str) -> Option<RepeatMode> {
    match s {
        "None" => Some(RepeatMode::None),
        "Track" => Some(RepeatMode::One),
        "Playlist" => Some(RepeatMode::All),
        _ => None,
    }
}

/// MPRIS `Seek(offset)`: past the end acts like Next, before the start seeks to 0.
pub fn seek_by_command(snap: &PlayerSnapshot, offset_us: i64, when: Instant) -> Option<Command> {
    snap.track.as_ref()?;
    let offset = us_to_secs(offset_us);
    let target = position_secs(snap, when) + offset;
    if let Some(d) = snap.duration()
        && target >= d
    {
        return Some(Command::Next);
    }
    if target < 0.0 { Some(Command::Seek(0.0)) } else { Some(Command::SeekBy(offset)) }
}

/// MPRIS `SetPosition(trackid, position)`: ignored when the track id is stale or the position
/// is outside the track, as the spec says.
pub fn set_position_command(snap: &PlayerSnapshot, trackid: &str, pos_us: i64) -> Option<Command> {
    let track = snap.track.as_ref()?;
    if trackid != track_object_path(&track.id) || pos_us < 0 {
        return None;
    }
    if let Some(d) = snap.duration()
        && pos_us > secs_to_us(d)
    {
        return None;
    }
    Some(Command::Seek(us_to_secs(pos_us)))
}

/// `https://music.youtube.com/watch?v=ID`, `youtube.com/watch?v=ID` or `youtu.be/ID` → ID.
pub fn parse_open_uri(uri: &str) -> Option<String> {
    let rest = uri.trim();
    let rest = rest.strip_prefix("https://").or_else(|| rest.strip_prefix("http://")).unwrap_or(rest);
    let (host, path_query) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("m.")).unwrap_or(&host);
    let path_query = path_query.split('#').next().unwrap_or("");
    let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
    let id = match host {
        "youtu.be" => path.split('/').next()?,
        "music.youtube.com" | "youtube.com" if path == "watch" => {
            query.split('&').find_map(|kv| kv.strip_prefix("v="))?
        }
        _ => return None,
    };
    let valid = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then(|| id.to_owned())
}

/// What MPRIS `OpenUri` sends: a one-track queue; the player fills in the metadata.
pub fn open_uri_command(uri: &str) -> Option<Command> {
    let id = parse_open_uri(uri)?;
    Some(Command::PlayTracks { tracks: vec![Track::new(id, "")], start: 0, source: QueueSource::None })
}

pub fn art_url(track: &Track) -> Option<String> {
    track.art_url(ART_SIZE)
}

/// `file://` URL for a local path, percent-encoding everything but unreserved bytes and `/`.
pub fn file_url(path: &Path) -> String {
    let mut s = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// What a session shows for the current track.
#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    pub trackid: String,
    pub length_us: Option<i64>,
    /// `file://` once the art is cached, else the https URL.
    pub art_url: Option<String>,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub url: String,
}

impl Metadata {
    /// None when nothing is loaded. `local_art` is the cached file for this track, if any.
    pub fn from_snapshot(snap: &PlayerSnapshot, local_art: Option<&Path>) -> Option<Self> {
        let t = snap.track.as_ref()?;
        Some(Self {
            trackid: track_object_path(&t.id),
            length_us: snap.duration().filter(|d| *d > 0.0).map(secs_to_us),
            art_url: local_art.map(file_url).or_else(|| art_url(t)),
            title: t.title.clone(),
            artists: t.artists.iter().map(|a| a.name.clone()).collect(),
            album: t.album.as_ref().map(|a| a.name.clone()),
            url: t.watch_url(),
        })
    }
}

/// Capability flags, the same on every platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
    pub can_go_next: bool,
    /// Previous restarts the track when more than 3 s in, so it works whenever one is loaded.
    pub can_go_previous: bool,
}

impl Caps {
    pub fn of(snap: &PlayerSnapshot) -> Self {
        let loaded = snap.track.is_some();
        Self {
            can_play: loaded,
            can_pause: loaded,
            can_seek: loaded && snap.duration().is_some(),
            can_go_next: snap.can_next,
            can_go_previous: loaded || snap.can_previous,
        }
    }
}

/// MPRIS player properties that can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prop {
    PlaybackStatus,
    LoopStatus,
    Rate,
    Shuffle,
    Metadata,
    Volume,
    CanGoNext,
    CanGoPrevious,
    CanPlay,
    CanPause,
    CanSeek,
}

impl Prop {
    pub fn name(self) -> &'static str {
        match self {
            Prop::PlaybackStatus => "PlaybackStatus",
            Prop::LoopStatus => "LoopStatus",
            Prop::Rate => "Rate",
            Prop::Shuffle => "Shuffle",
            Prop::Metadata => "Metadata",
            Prop::Volume => "Volume",
            Prop::CanGoNext => "CanGoNext",
            Prop::CanGoPrevious => "CanGoPrevious",
            Prop::CanPlay => "CanPlay",
            Prop::CanPause => "CanPause",
            Prop::CanSeek => "CanSeek",
        }
    }
}

const CAPS: [Prop; 5] = [Prop::CanPlay, Prop::CanPause, Prop::CanSeek, Prop::CanGoNext, Prop::CanGoPrevious];

/// What a player event changes in a media session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reaction {
    /// MPRIS properties to announce in `PropertiesChanged`.
    pub props: Vec<Prop>,
    /// MPRIS `Seeked(position)`, seconds. Only ever from [`PlayerEvent::Seeked`].
    pub seeked: Option<f64>,
    /// Now Playing / SMTC: republish elapsed time + rate (the OS extrapolates between updates).
    pub timeline: bool,
    /// A new track: publish its metadata at once and fetch its art.
    pub new_track: bool,
}

pub fn react(event: &PlayerEvent) -> Reaction {
    let mut r = Reaction::default();
    match event {
        PlayerEvent::TrackChanged(_) => {
            r.props.push(Prop::Metadata);
            r.props.extend(CAPS);
            r.timeline = true;
            r.new_track = true;
        }
        PlayerEvent::StatusChanged(_) => {
            r.props.push(Prop::PlaybackStatus);
            r.props.extend(CAPS);
            r.timeline = true;
        }
        PlayerEvent::Seeked(pos) => {
            r.seeked = Some(*pos);
            r.timeline = true;
        }
        PlayerEvent::DurationChanged(_) => {
            r.props.extend([Prop::Metadata, Prop::CanSeek]);
            r.timeline = true;
        }
        PlayerEvent::RateChanged(_) => {
            r.props.push(Prop::Rate);
            r.timeline = true;
        }
        // The clock's rate drops to 0 while buffering and comes back after.
        PlayerEvent::Buffering(_) => r.timeline = true,
        PlayerEvent::VolumeChanged { .. } => r.props.push(Prop::Volume),
        PlayerEvent::ShuffleChanged(_) => r.props.push(Prop::Shuffle),
        PlayerEvent::RepeatChanged(_) => r.props.push(Prop::LoopStatus),
        PlayerEvent::QueueChanged => r.props.extend([Prop::CanGoNext, Prop::CanGoPrevious]),
        PlayerEvent::LikeChanged(_) | PlayerEvent::Error(_) | PlayerEvent::Tick(_) | PlayerEvent::TrackEnded(_) => {}
    }
    r
}

/// A value a client just wrote, reported until the player confirms it or it expires. MPRIS
/// emits `PropertiesChanged` right after a write, before the player has applied it, and that
/// signal should carry the new value.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pending<T> {
    value: Option<(T, Instant)>,
}

impl<T: Copy> Pending<T> {
    pub fn set(&mut self, v: T, now: Instant) {
        self.value = Some((v, now));
    }

    pub fn get(&self, now: Instant) -> Option<T> {
        self.value.filter(|(_, at)| now.saturating_duration_since(*at) < PENDING_TTL).map(|(v, _)| v)
    }

    pub fn clear(&mut self) {
        self.value = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prune_core::{AlbumRef, ArtistRef, PlaybackStatus, PositionClock, Thumbnail};
    use std::sync::Arc;

    fn track() -> Track {
        let mut t = Track::new("aB-_1234567", "Weird Fishes / Arpeggi");
        t.artists = vec![ArtistRef { id: None, name: "Radiohead".into() }];
        t.album = Some(AlbumRef { id: "x".into(), name: "In Rainbows".into() });
        t.duration = Some(318.0);
        t.thumbnails = vec![Thumbnail {
            url: "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj".into(),
            width: 120,
            height: 120,
        }];
        t
    }

    fn playing(position: f64, at: Instant) -> PlayerSnapshot {
        PlayerSnapshot {
            status: PlaybackStatus::Playing,
            track: Some(Arc::new(track())),
            clock: PositionClock { position, at, rate: 1.0 },
            volume: 1.0,
            rate: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn trackid_paths_are_valid_and_lossless() {
        let a = track_object_path("aB-_1234567");
        assert_eq!(a, "/org/prune/track/aB_2d_5f1234567");
        assert_ne!(track_object_path("a-b"), track_object_path("a_b"));
        assert_ne!(track_object_path("a_2db"), track_object_path("a-b"));
        let elems = a.trim_start_matches('/').split('/');
        for e in elems {
            assert!(!e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        }
        assert!(!a.starts_with("/org/mpris"));
        assert_eq!(current_track_path(&PlayerSnapshot::default()), NO_TRACK_PATH);
    }

    #[test]
    fn microseconds_keep_fractions() {
        assert_eq!(secs_to_us(1.234567), 1_234_567);
        assert_eq!(us_to_secs(61_500_250), 61.50025);
        assert_eq!(secs_to_us(f64::NAN), 0);
    }

    #[test]
    fn position_extrapolates_at_get_time() {
        let t0 = Instant::now();
        let snap = playing(10.0, t0);
        assert_eq!(position_us(&snap, t0), 10_000_000);
        assert_eq!(position_us(&snap, t0 + Duration::from_millis(1500)), 11_500_000);
        // Faster playback moves faster.
        let mut fast = snap.clone();
        fast.clock.rate = 1.5;
        assert_eq!(position_us(&fast, t0 + Duration::from_secs(2)), 13_000_000);
        // Paused: frozen.
        let mut paused = snap.clone();
        paused.status = PlaybackStatus::Paused;
        paused.clock.rate = 0.0;
        assert_eq!(position_us(&paused, t0 + Duration::from_secs(5)), 10_000_000);
        // Never past the end of the track.
        assert_eq!(position_us(&snap, t0 + Duration::from_secs(1000)), 318_000_000);
        // Nothing loaded.
        assert_eq!(position_us(&PlayerSnapshot::default(), t0), 0);
    }

    #[test]
    fn clients_drift_while_the_clock_stands_still_in_playing() {
        let t0 = Instant::now();
        let mut loading = playing(0.0, t0);
        loading.clock.rate = 0.0;
        let client = ClientClock::read(&loading, t0);
        assert!(!client.drifted(&loading, t0 + Duration::from_millis(80)));
        // The audio starts 1.5 s later at 0: the client already counted 1.5 s.
        let later = t0 + Duration::from_millis(1500);
        let started = playing(0.0, later);
        assert!(client.drifted(&started, later));
        // In step with the audio, nothing to correct.
        let client = ClientClock::read(&started, later);
        assert!(!client.drifted(&started, later + Duration::from_secs(30)));
        // Paused clients don't extrapolate.
        let mut paused = started.clone();
        paused.status = PlaybackStatus::Paused;
        paused.clock = PositionClock { position: 3.0, at: later, rate: 0.0 };
        let client = ClientClock::read(&paused, later);
        assert!(!client.drifted(&paused, later + Duration::from_secs(10)));
    }

    #[test]
    fn play_pause_never_emits_seeked() {
        let events = [
            PlayerEvent::StatusChanged(PlaybackStatus::Paused),
            PlayerEvent::StatusChanged(PlaybackStatus::Playing),
            PlayerEvent::Tick(PositionClock::new(12.0, 1.0)),
            PlayerEvent::Buffering(true),
            PlayerEvent::Buffering(false),
            PlayerEvent::RateChanged(1.25),
            PlayerEvent::VolumeChanged { volume: 0.5, muted: false },
            PlayerEvent::TrackChanged(Some(Arc::new(track()))),
            PlayerEvent::DurationChanged(318.2),
        ];
        for e in &events {
            assert_eq!(react(e).seeked, None, "{e:?} must not emit Seeked");
        }
        let status = react(&PlayerEvent::StatusChanged(PlaybackStatus::Paused));
        assert!(status.props.contains(&Prop::PlaybackStatus));
        assert!(status.timeline);
    }

    #[test]
    fn seeked_only_from_player_seeked() {
        let r = react(&PlayerEvent::Seeked(42.123456));
        assert_eq!(r.seeked.map(secs_to_us), Some(42_123_456));
        assert!(r.props.is_empty());
        assert!(r.timeline);
    }

    #[test]
    fn events_map_to_properties() {
        let t = react(&PlayerEvent::TrackChanged(None));
        assert!(t.new_track && t.props.contains(&Prop::Metadata) && t.props.contains(&Prop::CanSeek));
        assert_eq!(react(&PlayerEvent::ShuffleChanged(true)).props, vec![Prop::Shuffle]);
        assert_eq!(react(&PlayerEvent::RepeatChanged(RepeatMode::One)).props, vec![Prop::LoopStatus]);
        assert_eq!(react(&PlayerEvent::VolumeChanged { volume: 0.2, muted: false }).props, vec![Prop::Volume]);
        assert!(react(&PlayerEvent::DurationChanged(1.0)).props.contains(&Prop::Metadata));
        // Ticks change nothing: clients extrapolate Position themselves.
        assert_eq!(react(&PlayerEvent::Tick(PositionClock::default())), Reaction::default());
    }

    #[test]
    fn set_position_ignores_stale_trackid_and_keeps_fractions() {
        let snap = playing(5.0, Instant::now());
        let id = current_track_path(&snap);
        assert_eq!(set_position_command(&snap, &id, 61_250_000), Some(Command::Seek(61.25)));
        assert_eq!(set_position_command(&snap, &track_object_path("otherTrack1"), 1_000_000), None);
        assert_eq!(set_position_command(&snap, &id, -1), None);
        assert_eq!(set_position_command(&snap, &id, 400_000_000), None);
        assert_eq!(set_position_command(&PlayerSnapshot::default(), NO_TRACK_PATH, 0), None);
    }

    #[test]
    fn seek_by_follows_the_spec() {
        let t0 = Instant::now();
        let snap = playing(100.0, t0);
        assert_eq!(seek_by_command(&snap, 2_500_000, t0), Some(Command::SeekBy(2.5)));
        assert_eq!(seek_by_command(&snap, -200_000_000, t0), Some(Command::Seek(0.0)));
        assert_eq!(seek_by_command(&snap, 300_000_000, t0), Some(Command::Next));
        assert_eq!(seek_by_command(&PlayerSnapshot::default(), 1, t0), None);
    }

    #[test]
    fn volume_round_trips() {
        for v in [0.39, 0.6, 0.75, 0.05, 1.0, 0.0] {
            let Command::SetVolume(f) = volume_commands(v, false)[0] else { panic!() };
            let snap = PlayerSnapshot { volume: f, ..Default::default() };
            assert_eq!(volume_to_mpris(&snap), v);
        }
        assert_eq!(volume_commands(1.7, false), vec![Command::SetVolume(1.0)]);
        assert_eq!(volume_commands(0.3, true), vec![Command::SetVolume(0.3), Command::SetMuted(false)]);
        assert!(volume_commands(f64::NAN, false).is_empty());
        let muted = PlayerSnapshot { volume: 0.4, muted: true, ..Default::default() };
        assert_eq!(volume_to_mpris(&muted), 0.0);
    }

    #[test]
    fn rate_and_loop_writes() {
        assert_eq!(rate_command(1.25), Some(Command::SetRate(1.25)));
        assert_eq!(rate_command(0.0), Some(Command::Pause));
        assert_eq!(rate_command(10.0), None);
        assert_eq!(f32_to_f64(1.1f32), 1.1);
        assert_eq!(loop_status_to_repeat("Playlist"), Some(RepeatMode::All));
        assert_eq!(loop_status_to_repeat("Track"), Some(RepeatMode::One));
        assert_eq!(loop_status_to_repeat("bogus"), None);
        for m in [RepeatMode::None, RepeatMode::All, RepeatMode::One] {
            assert_eq!(loop_status_to_repeat(m.mpris()), Some(m));
        }
    }

    #[test]
    fn open_uri_accepts_youtube_links() {
        let id = "dQw4w9WgXcQ";
        for u in [
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?list=RDAMVM&v=dQw4w9WgXcQ&feature=share",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#t=3",
            "http://youtu.be/dQw4w9WgXcQ?si=abc",
        ] {
            assert_eq!(parse_open_uri(u).as_deref(), Some(id), "{u}");
        }
        for u in ["https://example.com/watch?v=dQw4w9WgXcQ", "https://youtu.be/short", "file:///tmp/a.mp3"] {
            assert_eq!(parse_open_uri(u), None, "{u}");
        }
        let Some(Command::PlayTracks { tracks, start: 0, .. }) = open_uri_command("https://youtu.be/dQw4w9WgXcQ")
        else {
            panic!()
        };
        assert_eq!(&*tracks[0].id, id);
    }

    #[test]
    fn metadata_from_snapshot() {
        let mut snap = playing(0.0, Instant::now());
        let m = Metadata::from_snapshot(&snap, None).unwrap();
        assert_eq!(m.title, "Weird Fishes / Arpeggi");
        assert_eq!(m.artists, vec!["Radiohead".to_owned()]);
        assert_eq!(m.album.as_deref(), Some("In Rainbows"));
        assert_eq!(m.length_us, Some(318_000_000));
        assert_eq!(m.art_url.as_deref(), Some("https://lh3.googleusercontent.com/abc=w544-h544-l90-rj"));
        assert_eq!(m.url, "https://music.youtube.com/watch?v=aB-_1234567");
        // The decoder's duration wins once known.
        snap.duration = Some(318.5);
        assert_eq!(Metadata::from_snapshot(&snap, None).unwrap().length_us, Some(318_500_000));
        // Cached art switches to file://.
        let local = Metadata::from_snapshot(&snap, Some(Path::new("/tmp/My Art/aB.jpg"))).unwrap();
        assert_eq!(local.art_url.as_deref(), Some("file:///tmp/My%20Art/aB.jpg"));
        assert!(Metadata::from_snapshot(&PlayerSnapshot::default(), None).is_none());
    }

    #[test]
    fn caps_follow_the_snapshot() {
        let none = Caps::of(&PlayerSnapshot::default());
        assert!(!none.can_play && !none.can_seek && !none.can_go_previous);
        let mut snap = playing(0.0, Instant::now());
        snap.can_next = true;
        let c = Caps::of(&snap);
        assert!(c.can_play && c.can_pause && c.can_seek && c.can_go_next && c.can_go_previous);
    }

    #[test]
    fn pending_values_expire() {
        let t0 = Instant::now();
        let mut p = Pending::default();
        p.set(0.39, t0);
        assert_eq!(p.get(t0 + Duration::from_millis(100)), Some(0.39));
        assert_eq!(p.get(t0 + PENDING_TTL), None);
        p.clear();
        assert_eq!(p.get(t0), None);
    }
}
