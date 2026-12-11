//! Publishes a fake playing track to the OS media session and prints every remote-control
//! command for 20 s (or `demo <seconds>`). A tiny fake player applies the commands to the
//! snapshot, so Control Center / MPRIS clients see play, pause, seeks and rate changes.
//!
//! On macOS it also reads Now Playing back through the private MediaRemote framework, which
//! shows whether the info really registered (macOS may refuse that to unentitled processes).
//!
//!     cargo run -p prune-session --example demo -- 20
//!     cargo run -p prune-session --example demo -- 16 --self-test   # macOS: drive it via MediaRemote

use prune_core::{
    AlbumRef, ArtistRef, Command, Hub, LikeStatus, PlaybackStatus, PlayerEvent, PositionClock, Thumbnail, Track,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn track() -> Track {
    let mut t = Track::new("Weird_Fishes", "Weird Fishes / Arpeggi");
    t.artists = vec![ArtistRef { id: None, name: "Radiohead".into() }];
    t.album = Some(AlbumRef { id: "MPREb_in_rainbows".into(), name: "In Rainbows".into() });
    t.duration = Some(318.0);
    t.thumbnails = vec![Thumbnail {
        url: "https://lh3.googleusercontent.com/BAl1FqoDaFrpWSSrr95Yjii4fJSeitdRcVt7f-uOVrhxQfmo5ActMNysFErQfI-CiOZR4GH2fePoVQtd=w544-h544-l90-rj".into(),
        width: 544,
        height: 544,
    }];
    t
}

/// Applies commands the way prune-player would, and publishes the matching events.
fn fake_player(hub: Hub, start: Instant) {
    let rx = hub.command_receiver();
    while let Ok(cmd) = rx.recv() {
        println!("[{:6.2}s] command: {cmd:?}", start.elapsed().as_secs_f64());
        let snap = hub.snapshot();
        let pos = snap.clock.now();
        let rate = snap.rate as f64;
        let play = |hub: &Hub, playing: bool| {
            hub.update(|s| {
                s.status = if playing { PlaybackStatus::Playing } else { PlaybackStatus::Paused };
                s.clock = PositionClock::new(pos, if playing { rate } else { 0.0 });
            });
            hub.publish(PlayerEvent::StatusChanged(hub.read(|s| s.status)));
        };
        match cmd {
            Command::Play => play(&hub, true),
            Command::Pause | Command::Stop => play(&hub, false),
            Command::PlayPause => play(&hub, !snap.is_playing()),
            Command::Seek(t) | Command::SeekBy(t) => {
                let to = if matches!(cmd, Command::SeekBy(_)) { pos + t } else { t }.clamp(0.0, 318.0);
                hub.update(|s| s.clock = PositionClock::new(to, s.clock.rate));
                hub.publish(PlayerEvent::Seeked(to));
            }
            Command::SetRate(r) => {
                hub.update(|s| {
                    s.rate = r;
                    s.clock = PositionClock::new(pos, if s.is_playing() { r as f64 } else { 0.0 });
                });
                hub.publish(PlayerEvent::RateChanged(r));
            }
            Command::SetVolume(v) => {
                hub.update(|s| s.volume = v);
                hub.publish(PlayerEvent::VolumeChanged { volume: v, muted: snap.muted });
            }
            Command::SetShuffle(b) => {
                hub.update(|s| s.shuffle = b);
                hub.publish(PlayerEvent::ShuffleChanged(b));
            }
            Command::SetRepeat(m) => {
                hub.update(|s| s.repeat = m);
                hub.publish(PlayerEvent::RepeatChanged(m));
            }
            Command::ToggleLike | Command::ToggleDislike => {
                let want = if cmd == Command::ToggleLike { LikeStatus::Like } else { LikeStatus::Dislike };
                let like = snap
                    .track
                    .as_ref()
                    .map(|t| t.like)
                    .filter(|l| *l != want)
                    .map_or(LikeStatus::Indifferent, |_| want);
                hub.update(|s| {
                    if let Some(t) = &mut s.track {
                        Arc::make_mut(t).like = like;
                    }
                });
                hub.publish(PlayerEvent::LikeChanged(like));
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let secs: u64 = args.iter().find_map(|s| s.parse().ok()).unwrap_or(20);
    let self_test = args.iter().any(|a| a == "--self-test");
    let hub = Hub::new();
    let t = Arc::new(track());
    hub.update(|s| {
        s.status = PlaybackStatus::Playing;
        s.track = Some(t.clone());
        s.duration = Some(318.0);
        s.clock = PositionClock::new(42.5, 1.0);
        s.volume = 0.39;
        s.rate = 1.0;
        s.can_next = true;
        s.can_previous = true;
        s.queue_len = 3;
        s.queue_index = Some(1);
    });

    let opts = prune_session::SessionOptions {
        art_cache_dir: std::env::temp_dir().join("prune-session-demo-art"),
        ..Default::default()
    };
    let session = prune_session::start(hub.clone(), opts).expect("media session");
    println!("session started: {session:?} (pid {})", std::process::id());
    hub.publish(PlayerEvent::TrackChanged(Some(t)));
    hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Playing));
    hub.publish(PlayerEvent::Seeked(42.5));

    let start = Instant::now();
    let h = hub.clone();
    std::thread::spawn(move || fake_player(h, start));

    let deadline = start + Duration::from_secs(secs);
    #[cfg(target_os = "macos")]
    macos::run_until(deadline, &hub, self_test);
    #[cfg(not(target_os = "macos"))]
    let _ = self_test;
    #[cfg(not(target_os = "macos"))]
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    drop(session);
    println!("session stopped");
}

#[cfg(target_os = "macos")]
mod macos {
    //! Reads Now Playing back through MediaRemote (the private framework behind Control
    //! Center) and, with `--self-test`, drives our remote-command handlers through it.
    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    use objc2_foundation::{NSDictionary, NSNumber, NSString};
    use prune_core::Hub;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type GetInfo = unsafe extern "C" fn(&DispatchQueue, &block2::DynBlock<dyn Fn(*const AnyObject)>);
    type GetPid = unsafe extern "C" fn(&DispatchQueue, &block2::DynBlock<dyn Fn(c_int)>);
    type SendCommand = unsafe extern "C" fn(u32, *const AnyObject) -> u8;

    fn sym_ptr(name: &CStr) -> *mut c_void {
        const PATH: &CStr = c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote";
        // SAFETY: dlopen/dlsym with valid C strings.
        unsafe {
            let h = dlopen(PATH.as_ptr(), 1);
            if h.is_null() { std::ptr::null_mut() } else { dlsym(h, name.as_ptr()) }
        }
    }

    fn sym<T: Copy>(name: &CStr) -> Option<T> {
        let p = sym_ptr(name);
        // SAFETY: the caller names the function's real type.
        (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
    }

    fn describe(v: &AnyObject) -> String {
        let d: Retained<NSString> = unsafe { msg_send![v, description] };
        d.to_string()
    }

    /// Asks MediaRemote for the current Now Playing entry and checks that extrapolating it
    /// (elapsed + time since its timestamp × rate) agrees with our clock.
    fn probe(label: &'static str, hub: &Hub, dump: bool) {
        let Some(get_info) = sym::<GetInfo>(c"MRMediaRemoteGetNowPlayingInfo") else {
            println!("[probe {label}] MediaRemote not available");
            return;
        };
        if let Some(get_pid) = sym::<GetPid>(c"MRMediaRemoteGetNowPlayingApplicationPID") {
            let block = RcBlock::new(move |pid: c_int| {
                let ours = std::process::id() as c_int;
                println!("[probe {label}] now playing app pid {pid} ({})", if pid == ours { "us" } else { "NOT us" });
            });
            unsafe { get_pid(DispatchQueue::main(), &block) };
        }
        let hub = hub.clone();
        let block = RcBlock::new(move |info: *const AnyObject| {
            // SAFETY: MediaRemote passes a CFDictionaryRef (toll-free bridged) or NULL.
            let Some(info) = (unsafe { info.cast::<NSDictionary<NSString, AnyObject>>().as_ref() }) else {
                println!("[probe {label}] MediaRemote returned no now playing info");
                return;
            };
            let get = |k: &str| info.objectForKey(&NSString::from_str(&format!("kMRMediaRemoteNowPlayingInfo{k}")));
            let num = |k: &str| get(k).map(|v| unsafe { msg_send![&*v, doubleValue] }).unwrap_or(f64::NAN);
            if dump {
                for key in info.keys() {
                    let k = key.to_string();
                    let v = info.objectForKey(&key).map(|v| {
                        if k == "kMRMediaRemoteNowPlayingInfoArtworkData" {
                            let len: usize = unsafe { msg_send![&*v, length] };
                            format!("<{len} bytes>")
                        } else {
                            describe(&v)
                        }
                    });
                    println!("    {k} = {}", v.unwrap_or_default());
                }
            }
            let elapsed = num("ElapsedTime");
            let rate = num("PlaybackRate");
            let since: f64 = get("Timestamp").map(|t| unsafe { msg_send![&*t, timeIntervalSinceNow] }).unwrap_or(0.0);
            let extrapolated = elapsed + -since * if rate.is_nan() { 0.0 } else { rate };
            let ours = hub.snapshot().clock.now();
            let title = get("Title").map(|v| describe(&v)).unwrap_or_default();
            let art = get("ArtworkData").map(|v| unsafe { msg_send![&*v, length] }).unwrap_or(0usize);
            println!(
                "[probe {label}] '{title}' elapsed {elapsed:.3} rate {rate} art {art} B | extrapolated {extrapolated:.3} vs our clock {ours:.3} (Δ {:.1} ms)",
                (extrapolated - ours) * 1000.0
            );
        });
        unsafe { get_info(DispatchQueue::main(), &block) };
    }

    /// MRMediaRemoteSendCommand: what Control Center / media keys do.
    fn send(cmd: u32, option: Option<(&CStr, f64)>) {
        let Some(send) = sym::<SendCommand>(c"MRMediaRemoteSendCommand") else { return };
        let dict = option.and_then(|(key, value)| {
            let key = sym_ptr(key) as *const *const NSString;
            // SAFETY: the symbol is a CFStringRef constant.
            let key = unsafe { key.as_ref()?.as_ref()? };
            Some(NSDictionary::from_slices(&[key], &[&*NSNumber::new_f64(value)]))
        });
        let ptr = dict.as_ref().map_or(std::ptr::null(), |d| &**d as *const _ as *const AnyObject);
        let ok = unsafe { send(cmd, ptr) };
        println!("[self-test] MRMediaRemoteSendCommand({cmd}, {option:?}) -> {ok}");
    }

    enum Step {
        Probe(&'static str, bool),
        Send(u32, Option<(&'static CStr, f64)>),
    }

    pub fn run_until(deadline: Instant, hub: &Hub, self_test: bool) {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut steps: Vec<(Instant, Step)> = vec![(at(3.0), Step::Probe("start", true))];
        if self_test {
            const POS: &CStr = c"kMRMediaRemoteOptionPlaybackPosition";
            const SKIP: &CStr = c"kMRMediaRemoteOptionSkipInterval";
            const RATE: &CStr = c"kMRMediaRemoteOptionPlaybackRate";
            steps.extend([
                (at(4.0), Step::Send(2, None)), // toggle play/pause
                (at(5.0), Step::Probe("after pause", false)),
                (at(5.5), Step::Send(24, Some((POS, 100.25)))), // seek to position
                (at(6.5), Step::Probe("after seek to 100.25", false)),
                (at(7.0), Step::Send(2, None)),
                (at(8.0), Step::Probe("after play", false)),
                (at(8.5), Step::Send(17, Some((SKIP, 10.0)))), // skip forward
                (at(9.5), Step::Probe("after skip +10", false)),
                (at(10.0), Step::Send(19, Some((RATE, 1.5)))), // change rate
                (at(11.0), Step::Probe("after rate 1.5", false)),
                (at(11.5), Step::Send(21, None)), // like
                (at(12.0), Step::Send(4, None)),  // next
            ]);
        }
        steps.push((deadline - Duration::from_millis(1500), Step::Probe("end", false)));
        while Instant::now() < deadline {
            // The main run loop drains the main dispatch queue, where the session works.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.05, false);
            if let Some(i) = steps.iter().position(|(when, _)| Instant::now() >= *when) {
                match steps.remove(i).1 {
                    Step::Probe(label, dump) => probe(label, hub, dump),
                    Step::Send(cmd, opt) => send(cmd, opt),
                }
            }
        }
    }
}
