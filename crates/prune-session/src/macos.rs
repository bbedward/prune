//! macOS: `MPNowPlayingInfoCenter` for what is playing, `MPRemoteCommandCenter` for media keys,
//! Control Center, the lock screen, AirPods and the Touch Bar.
//!
//! Now Playing extrapolates position itself from elapsed time + playback rate, so this publishes
//! the clock's position and rate at the moment of each update and only updates when the clock
//! jumps or changes rate (track, status, seek, rate, duration, buffering), never on ticks.
//!
//! Every MediaPlayer call runs on the main queue. Apple documents `MPRemoteCommandCenter`
//! handlers as main-thread and `MPNowPlayingInfoCenter` as usable anywhere, but funnelling both
//! through the main queue keeps them ordered and matches what AppKit apps do. Prune's main thread
//! runs an `NSApplication` (Rune), which drains the main queue; a process whose main thread
//! never runs a run loop never publishes.

use crate::art::ArtCache;
use crate::logic::{self, SKIP_INTERVAL};
use crate::pump::{self, Wake};
use crate::{SessionError, SessionHandle, SessionOptions};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSArray, NSData, NSMutableDictionary, NSNumber, NSString};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPChangePlaybackRateCommandEvent, MPMediaItemArtwork,
    MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork,
    MPMediaItemPropertyPlaybackDuration, MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoMediaType,
    MPNowPlayingInfoPropertyDefaultPlaybackRate, MPNowPlayingInfoPropertyElapsedPlaybackTime,
    MPNowPlayingInfoPropertyMediaType, MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState,
    MPRemoteCommand, MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
    MPSkipIntervalCommandEvent,
};
use prune_core::{Command, Hub, LikeStatus, PlaybackStatus, PlayerEvent, VideoId};
use std::cell::RefCell;
use std::path::Path;
use std::ptr::NonNull;
use std::time::Instant;

/// Rates offered by `changePlaybackRateCommand`.
const RATES: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// Main-thread state: registered command targets and the current track's artwork.
#[derive(Default)]
struct MainState {
    targets: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
    artwork: Option<(VideoId, Retained<MPMediaItemArtwork>)>,
}

thread_local! {
    static MAIN: RefCell<MainState> = RefCell::new(MainState::default());
}

/// Runs `f` on the main thread: now if we are on it, else queued on the main dispatch queue.
fn on_main(f: impl FnOnce() + Send + 'static) {
    if MainThreadMarker::new().is_some() {
        f();
    } else {
        DispatchQueue::main().exec_async(f);
    }
}

pub(crate) fn start(hub: Hub, opts: SessionOptions) -> Result<SessionHandle, SessionError> {
    let events = hub.subscribe();
    let (art_tx, art_rx) = pump::art_channel();
    let art = ArtCache::new(opts.art_cache_dir.clone(), Box::new(move |id, path| drop(art_tx.send((id, path)))));

    let h = hub.clone();
    on_main(move || register_commands(&h));

    let mut session = Session { hub: hub.clone(), art };
    session.track_changed();
    let pump = pump::spawn("prune-nowplaying", events, art_rx, move |wake| session.handle(wake))?;

    Ok(SessionHandle::new(move || {
        drop(pump);
        on_main(unregister);
    }))
}

struct Session {
    hub: Hub,
    art: ArtCache,
}

impl Session {
    fn handle(&mut self, wake: Wake) {
        match wake {
            Wake::Event(ev) => {
                let r = logic::react(&ev);
                if r.new_track {
                    self.track_changed();
                } else if r.timeline {
                    self.publish();
                }
                if let PlayerEvent::LikeChanged(like) = ev {
                    on_main(move || set_like(like));
                }
            }
            Wake::ArtReady(id, path) => {
                let current = self.hub.read(|s| s.track.as_ref().is_some_and(|t| t.id == id));
                if current {
                    self.load_artwork(id, &path);
                }
            }
        }
    }

    /// Publishes the new track at once; artwork follows when it is cached.
    fn track_changed(&mut self) {
        let track = self.hub.read(|s| s.track.clone());
        let like = track.as_ref().map_or(LikeStatus::Indifferent, |t| t.like);
        on_main(move || set_like(like));
        if let Some(t) = track
            && let Some(path) = self.art.request(&t)
        {
            self.load_artwork(t.id.clone(), &path);
            return;
        }
        self.publish();
    }

    fn load_artwork(&self, id: VideoId, path: &Path) {
        let bytes = std::fs::read(path).ok();
        let hub = self.hub.clone();
        on_main(move || {
            if let Some(artwork) = bytes.as_deref().and_then(artwork_from_bytes) {
                MAIN.with_borrow_mut(|m| m.artwork = Some((id, artwork)));
            }
            publish_now_playing(&hub);
        });
    }

    fn publish(&self) {
        let hub = self.hub.clone();
        on_main(move || publish_now_playing(&hub));
    }
}

fn artwork_from_bytes(bytes: &[u8]) -> Option<Retained<MPMediaItemArtwork>> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let size = image.size();
    let handler = RcBlock::new(move |_size| -> NonNull<NSImage> { NonNull::from(&*image) });
    // SAFETY: the block returns a valid NSImage, kept alive by the block itself.
    Some(unsafe { MPMediaItemArtwork::initWithBoundsSize_requestHandler(MPMediaItemArtwork::alloc(), size, &handler) })
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// Builds and sets `nowPlayingInfo` from the snapshot as it is now (main thread).
fn publish_now_playing(hub: &Hub) {
    let snap = hub.snapshot();
    // SAFETY: MediaPlayer calls with valid arguments; the key statics are framework constants.
    unsafe {
        let center = MPNowPlayingInfoCenter::defaultCenter();
        let Some(track) = snap.track.as_ref() else {
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
            return;
        };
        let info: Retained<NSMutableDictionary<NSString, AnyObject>> = NSMutableDictionary::new();
        let put = |key: &NSString, value: &AnyObject| info.insert(key, value);
        put(MPMediaItemPropertyTitle, &ns(&track.title));
        put(MPMediaItemPropertyArtist, &ns(&track.artist_line()));
        if let Some(album) = &track.album {
            put(MPMediaItemPropertyAlbumTitle, &ns(&album.name));
        }
        if let Some(d) = snap.duration() {
            put(MPMediaItemPropertyPlaybackDuration, &NSNumber::new_f64(d));
        }
        put(MPNowPlayingInfoPropertyDefaultPlaybackRate, &NSNumber::new_f64(logic::f32_to_f64(snap.rate)));
        put(MPNowPlayingInfoPropertyMediaType, &NSNumber::new_usize(MPNowPlayingInfoMediaType::Audio.0));
        MAIN.with_borrow(|m| {
            if let Some((id, artwork)) = &m.artwork
                && *id == track.id
            {
                put(MPMediaItemPropertyArtwork, artwork);
            }
        });
        // The pair macOS extrapolates from, exactly like PositionClock::now(); sampled last.
        put(
            MPNowPlayingInfoPropertyElapsedPlaybackTime,
            &NSNumber::new_f64(logic::position_secs(&snap, Instant::now())),
        );
        put(MPNowPlayingInfoPropertyPlaybackRate, &NSNumber::new_f64(snap.clock.rate));
        center.setNowPlayingInfo(Some(&info));
        center.setPlaybackState(match snap.status {
            PlaybackStatus::Playing => MPNowPlayingPlaybackState::Playing,
            PlaybackStatus::Paused => MPNowPlayingPlaybackState::Paused,
            PlaybackStatus::Stopped => MPNowPlayingPlaybackState::Stopped,
        });
    }
}

fn set_like(like: LikeStatus) {
    // SAFETY: plain property setters on the shared command center.
    unsafe {
        let center = MPRemoteCommandCenter::sharedCommandCenter();
        center.likeCommand().setActive(like == LikeStatus::Like);
        center.dislikeCommand().setActive(like == LikeStatus::Dislike);
    }
}

/// Adds a handler to `cmd` that turns its event into a hub command.
fn add(
    state: &mut MainState,
    cmd: Retained<MPRemoteCommand>,
    hub: &Hub,
    f: impl Fn(&MPRemoteCommandEvent) -> Option<Command> + 'static,
) {
    let hub = hub.clone();
    let block = RcBlock::new(move |ev: NonNull<MPRemoteCommandEvent>| {
        // SAFETY: MediaPlayer passes a valid event for the duration of the call.
        match f(unsafe { ev.as_ref() }) {
            Some(c) => {
                hub.send(c);
                MPRemoteCommandHandlerStatus::Success
            }
            None => MPRemoteCommandHandlerStatus::CommandFailed,
        }
    });
    // SAFETY: the block has the signature MediaPlayer expects.
    unsafe {
        cmd.setEnabled(true);
        let target = cmd.addTargetWithHandler(&block);
        state.targets.push((cmd, target));
    }
}

fn register_commands(hub: &Hub) {
    MAIN.with_borrow_mut(|state| {
        // SAFETY: shared command center accessors and setters on the main thread.
        unsafe {
            let c = MPRemoteCommandCenter::sharedCommandCenter();
            add(state, c.playCommand(), hub, |_| Some(Command::Play));
            add(state, c.pauseCommand(), hub, |_| Some(Command::Pause));
            add(state, c.togglePlayPauseCommand(), hub, |_| Some(Command::PlayPause));
            add(state, c.stopCommand(), hub, |_| Some(Command::Stop));
            add(state, c.nextTrackCommand(), hub, |_| Some(Command::Next));
            add(state, c.previousTrackCommand(), hub, |_| Some(Command::Previous));
            add(state, Retained::into_super(c.changePlaybackPositionCommand()), hub, |ev| {
                let ev = ev.downcast_ref::<MPChangePlaybackPositionCommandEvent>()?;
                Some(Command::Seek(ev.positionTime().max(0.0)))
            });

            let intervals = NSArray::from_retained_slice(&[NSNumber::new_f64(SKIP_INTERVAL)]);
            let fwd = c.skipForwardCommand();
            fwd.setPreferredIntervals(&intervals);
            add(state, Retained::into_super(fwd), hub, |ev| {
                let ev = ev.downcast_ref::<MPSkipIntervalCommandEvent>()?;
                Some(Command::SeekBy(ev.interval()))
            });
            let back = c.skipBackwardCommand();
            back.setPreferredIntervals(&intervals);
            add(state, Retained::into_super(back), hub, |ev| {
                let ev = ev.downcast_ref::<MPSkipIntervalCommandEvent>()?;
                Some(Command::SeekBy(-ev.interval()))
            });

            let rate = c.changePlaybackRateCommand();
            let rates: Vec<_> = RATES.iter().map(|r| NSNumber::new_f64(*r)).collect();
            rate.setSupportedPlaybackRates(&NSArray::from_retained_slice(&rates));
            add(state, Retained::into_super(rate), hub, |ev| {
                let ev = ev.downcast_ref::<MPChangePlaybackRateCommandEvent>()?;
                logic::rate_command(ev.playbackRate() as f64)
            });

            let like = c.likeCommand();
            like.setLocalizedTitle(&ns("Like"));
            add(state, Retained::into_super(like), hub, |_| Some(Command::ToggleLike));
            let dislike = c.dislikeCommand();
            dislike.setLocalizedTitle(&ns("Dislike"));
            add(state, Retained::into_super(dislike), hub, |_| Some(Command::ToggleDislike));
        }
    });
}

fn unregister() {
    MAIN.with_borrow_mut(|state| {
        // SAFETY: removing our own targets and clearing our own now-playing entry.
        unsafe {
            for (cmd, target) in state.targets.drain(..) {
                cmd.removeTarget(Some(&target));
                cmd.setEnabled(false);
            }
            state.artwork = None;
            let center = MPNowPlayingInfoCenter::defaultCenter();
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
        }
    });
}
