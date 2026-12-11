//! Windows: System Media Transport Controls (the media flyout, lock screen and media keys).
//!
//! With `SessionOptions::hwnd` the controls belong to that window
//! (`ISystemMediaTransportControlsInterop::GetForWindow`); without it they come from a
//! `Windows.Media.Playback.MediaPlayer` whose own command handling is turned off, which works
//! for unpackaged desktop apps without a window handle.
//!
//! UNTESTED: this module is only `cargo check`ed from macOS; it has not run on Windows yet.

use crate::logic::{self, Caps, Prop};
use crate::pump::{self, Wake};
use crate::{SessionError, SessionHandle, SessionOptions};
use prune_core::{Command, Hub, PlaybackStatus, PlayerEvent, RepeatMode};
use std::time::{Duration, Instant};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Playback::MediaPlayer;
use windows::Media::{
    AutoRepeatModeChangeRequestedEventArgs, MediaPlaybackAutoRepeatMode, MediaPlaybackStatus, MediaPlaybackType,
    PlaybackPositionChangeRequestedEventArgs, PlaybackRateChangeRequestedEventArgs,
    ShuffleEnabledChangeRequestedEventArgs, SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows_core::{HSTRING, Ref};

/// The flyout does not extrapolate forever; refresh the timeline this often while playing.
const TIMELINE_REFRESH: Duration = Duration::from_secs(5);

fn err(e: windows_core::Error) -> SessionError {
    SessionError::Platform(e.to_string())
}

fn span(secs: f64) -> TimeSpan {
    // 100 ns units.
    TimeSpan { Duration: (secs.max(0.0) * 1e7).round() as i64 }
}

type RemoveHandler = fn(&SystemMediaTransportControls, i64) -> windows_core::Result<()>;

struct Controls {
    smtc: SystemMediaTransportControls,
    /// Keeps the MediaPlayer-borrowed controls alive when there is no window.
    _player: Option<MediaPlayer>,
    tokens: Vec<(RemoveHandler, i64)>,
}

impl Drop for Controls {
    fn drop(&mut self) {
        for (remove, token) in self.tokens.drain(..) {
            let _ = remove(&self.smtc, token);
        }
        let _ = self.smtc.DisplayUpdater().and_then(|d| d.ClearAll().and_then(|_| d.Update()));
        let _ = self.smtc.SetIsEnabled(false);
    }
}

fn controls_for(hwnd: Option<isize>) -> windows_core::Result<(SystemMediaTransportControls, Option<MediaPlayer>)> {
    if let Some(hwnd) = hwnd {
        let interop = windows_core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: the caller hands us its top-level window.
        let smtc = unsafe { interop.GetForWindow::<SystemMediaTransportControls>(HWND(hwnd as *mut _)) }?;
        return Ok((smtc, None));
    }
    let player = MediaPlayer::new()?;
    player.CommandManager()?.SetIsEnabled(false)?;
    Ok((player.SystemMediaTransportControls()?, Some(player)))
}

fn register(c: &mut Controls, hub: &Hub) -> windows_core::Result<()> {
    let smtc = &c.smtc;
    smtc.SetIsEnabled(true)?;
    smtc.SetIsPlayEnabled(true)?;
    smtc.SetIsPauseEnabled(true)?;
    smtc.SetIsStopEnabled(true)?;

    let h = hub.clone();
    let t = smtc.ButtonPressed(&TypedEventHandler::new(
        move |_, args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let cmd = match args.Button()? {
                SystemMediaTransportControlsButton::Play => Command::Play,
                SystemMediaTransportControlsButton::Pause => Command::Pause,
                SystemMediaTransportControlsButton::Stop => Command::Stop,
                SystemMediaTransportControlsButton::Next => Command::Next,
                SystemMediaTransportControlsButton::Previous => Command::Previous,
                SystemMediaTransportControlsButton::FastForward => Command::SeekBy(logic::SKIP_INTERVAL),
                SystemMediaTransportControlsButton::Rewind => Command::SeekBy(-logic::SKIP_INTERVAL),
                _ => return Ok(()),
            };
            h.send(cmd);
            Ok(())
        },
    ))?;
    c.tokens.push((SystemMediaTransportControls::RemoveButtonPressed, t));

    let h = hub.clone();
    let t = smtc.PlaybackPositionChangeRequested(&TypedEventHandler::new(
        move |_, args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
            if let Some(args) = args.as_ref() {
                // Fractions of a second are kept (pear-desktop#4768).
                h.send(Command::Seek(args.RequestedPlaybackPosition()?.Duration as f64 / 1e7));
            }
            Ok(())
        },
    ))?;
    c.tokens.push((SystemMediaTransportControls::RemovePlaybackPositionChangeRequested, t));

    let h = hub.clone();
    let t = smtc.PlaybackRateChangeRequested(&TypedEventHandler::new(
        move |_, args: Ref<PlaybackRateChangeRequestedEventArgs>| {
            if let Some(cmd) = args.as_ref().and_then(|a| a.RequestedPlaybackRate().ok()).and_then(logic::rate_command)
            {
                h.send(cmd);
            }
            Ok(())
        },
    ))?;
    c.tokens.push((SystemMediaTransportControls::RemovePlaybackRateChangeRequested, t));

    let h = hub.clone();
    let t = smtc.ShuffleEnabledChangeRequested(&TypedEventHandler::new(
        move |_, args: Ref<ShuffleEnabledChangeRequestedEventArgs>| {
            if let Some(args) = args.as_ref() {
                h.send(Command::SetShuffle(args.RequestedShuffleEnabled()?));
            }
            Ok(())
        },
    ))?;
    c.tokens.push((SystemMediaTransportControls::RemoveShuffleEnabledChangeRequested, t));

    let h = hub.clone();
    let t = smtc.AutoRepeatModeChangeRequested(&TypedEventHandler::new(
        move |_, args: Ref<AutoRepeatModeChangeRequestedEventArgs>| {
            if let Some(args) = args.as_ref() {
                let mode = match args.RequestedAutoRepeatMode()? {
                    MediaPlaybackAutoRepeatMode::Track => RepeatMode::One,
                    MediaPlaybackAutoRepeatMode::List => RepeatMode::All,
                    _ => RepeatMode::None,
                };
                h.send(Command::SetRepeat(mode));
            }
            Ok(())
        },
    ))?;
    c.tokens.push((SystemMediaTransportControls::RemoveAutoRepeatModeChangeRequested, t));
    Ok(())
}

pub(crate) fn start(hub: Hub, opts: SessionOptions) -> Result<SessionHandle, SessionError> {
    let events = hub.subscribe();
    let (smtc, player) = controls_for(opts.hwnd).map_err(err)?;
    let mut controls = Controls { smtc, _player: player, tokens: Vec::new() };
    register(&mut controls, &hub).map_err(err)?;

    // SMTC fetches the https thumbnail itself, so there is no art download here.
    let (_art_tx, art_rx) = pump::art_channel();
    let mut s = Session { hub: hub.clone(), controls, last_timeline: Instant::now() };
    s.refresh_all();
    let pump = pump::spawn("prune-smtc", events, art_rx, move |wake| s.handle(wake))?;
    Ok(SessionHandle::new(move || drop(pump)))
}

struct Session {
    hub: Hub,
    controls: Controls,
    last_timeline: Instant,
}

impl Session {
    fn handle(&mut self, wake: Wake) {
        let Wake::Event(ev) = wake else { return };
        let r = logic::react(&ev);
        let result = (|| -> windows_core::Result<()> {
            if r.new_track {
                self.display()?;
            }
            for p in &r.props {
                self.prop(*p)?;
            }
            let playing_tick = matches!(ev, PlayerEvent::Tick(_)) && self.last_timeline.elapsed() >= TIMELINE_REFRESH;
            if r.timeline || playing_tick {
                self.timeline()?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            tracing::debug!(target: "prune_session", "SMTC update: {e}");
        }
    }

    fn refresh_all(&mut self) {
        let _ = self.display();
        for p in [Prop::PlaybackStatus, Prop::Rate, Prop::Shuffle, Prop::LoopStatus, Prop::CanGoNext] {
            let _ = self.prop(p);
        }
        let _ = self.timeline();
    }

    fn display(&mut self) -> windows_core::Result<()> {
        let snap = self.hub.snapshot();
        let d = self.controls.smtc.DisplayUpdater()?;
        let Some(t) = snap.track.as_ref() else {
            d.ClearAll()?;
            return d.Update();
        };
        d.SetType(MediaPlaybackType::Music)?;
        let m = d.MusicProperties()?;
        m.SetTitle(&HSTRING::from(t.title.as_str()))?;
        m.SetArtist(&HSTRING::from(t.artist_line()))?;
        m.SetAlbumTitle(&HSTRING::from(t.album.as_ref().map_or("", |a| a.name.as_str())))?;
        if let Some(url) = logic::art_url(t) {
            let uri = Uri::CreateUri(&HSTRING::from(url))?;
            d.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
        }
        d.Update()
    }

    fn prop(&mut self, p: Prop) -> windows_core::Result<()> {
        let snap = self.hub.snapshot();
        let smtc = &self.controls.smtc;
        let caps = Caps::of(&snap);
        match p {
            Prop::PlaybackStatus => smtc.SetPlaybackStatus(match snap.status {
                PlaybackStatus::Playing => MediaPlaybackStatus::Playing,
                PlaybackStatus::Paused => MediaPlaybackStatus::Paused,
                PlaybackStatus::Stopped => {
                    if snap.track.is_some() {
                        MediaPlaybackStatus::Stopped
                    } else {
                        MediaPlaybackStatus::Closed
                    }
                }
            }),
            Prop::Rate => smtc.SetPlaybackRate(logic::f32_to_f64(snap.rate)),
            Prop::Shuffle => smtc.SetShuffleEnabled(snap.shuffle),
            Prop::LoopStatus => smtc.SetAutoRepeatMode(match snap.repeat {
                RepeatMode::None => MediaPlaybackAutoRepeatMode::None,
                RepeatMode::One => MediaPlaybackAutoRepeatMode::Track,
                RepeatMode::All => MediaPlaybackAutoRepeatMode::List,
            }),
            Prop::CanGoNext | Prop::CanGoPrevious => {
                smtc.SetIsNextEnabled(caps.can_go_next)?;
                smtc.SetIsPreviousEnabled(caps.can_go_previous)
            }
            Prop::CanPlay | Prop::CanPause => {
                smtc.SetIsPlayEnabled(caps.can_play)?;
                smtc.SetIsPauseEnabled(caps.can_pause)
            }
            Prop::Metadata => self.display(),
            Prop::CanSeek | Prop::Volume => Ok(()),
        }
    }

    /// Position from the clock at this instant; the flyout extrapolates with the playback rate.
    fn timeline(&mut self) -> windows_core::Result<()> {
        let snap = self.hub.snapshot();
        let tl = SystemMediaTransportControlsTimelineProperties::new()?;
        let end = snap.duration().unwrap_or(0.0);
        tl.SetStartTime(span(0.0))?;
        tl.SetMinSeekTime(span(0.0))?;
        tl.SetEndTime(span(end))?;
        tl.SetMaxSeekTime(span(end))?;
        tl.SetPosition(span(logic::position_secs(&snap, Instant::now())))?;
        self.controls.smtc.UpdateTimelineProperties(&tl)?;
        self.last_timeline = Instant::now();
        Ok(())
    }
}
