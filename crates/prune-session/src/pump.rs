//! The thread every platform runs: it waits for player events and finished art downloads and
//! hands them to the platform's handler, until the session is dropped.

use crossbeam_channel::{Receiver, Sender, select};
use prune_core::{PlayerEvent, VideoId};
use std::path::PathBuf;
use std::thread::JoinHandle;

pub(crate) enum Wake {
    Event(PlayerEvent),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ArtReady(VideoId, PathBuf),
}

pub(crate) struct Pump {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// A track's cover art landed on disk.
pub(crate) type ArtReady = (VideoId, PathBuf);

pub(crate) fn art_channel() -> (Sender<ArtReady>, Receiver<ArtReady>) {
    crossbeam_channel::unbounded()
}

pub(crate) fn spawn(
    name: &str,
    events: Receiver<PlayerEvent>,
    mut art: Receiver<ArtReady>,
    mut handle: impl FnMut(Wake) + Send + 'static,
) -> std::io::Result<Pump> {
    let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
    let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
        loop {
            select! {
                recv(stop_rx) -> _ => break,
                recv(events) -> ev => match ev {
                    Ok(ev) => handle(Wake::Event(ev)),
                    Err(_) => break,
                },
                recv(art) -> a => match a {
                    Ok((id, path)) => handle(Wake::ArtReady(id, path)),
                    Err(_) => art = crossbeam_channel::never(),
                },
            }
        }
    })?;
    Ok(Pump { stop: Some(stop_tx), thread: Some(thread) })
}

impl Drop for Pump {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.try_send(());
        }
        if let Some(t) = self.thread.take()
            && t.thread().id() != std::thread::current().id()
        {
            let _ = t.join();
        }
    }
}
