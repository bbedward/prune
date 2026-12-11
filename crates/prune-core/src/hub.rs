//! The hub joins the player to everyone else: a command channel in, an event broadcast out, and a
//! snapshot anyone can read without asking.

use crate::player::{Command, PlayerEvent, PlayerSnapshot};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;

type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

struct Inner {
    commands: Sender<Command>,
    command_rx: Receiver<Command>,
    subscribers: Mutex<Vec<Sender<PlayerEvent>>>,
    snapshot: RwLock<PlayerSnapshot>,
    wakers: Mutex<Vec<Waker>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        let (commands, command_rx) = unbounded();
        Self {
            inner: Arc::new(Inner {
                commands,
                command_rx,
                subscribers: Mutex::new(Vec::new()),
                snapshot: RwLock::new(PlayerSnapshot { volume: 1.0, rate: 1.0, ..Default::default() }),
                wakers: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Ask the player to do something. Never blocks.
    pub fn send(&self, cmd: Command) {
        let _ = self.inner.commands.send(cmd);
    }

    /// The player's end of the command channel.
    pub fn command_receiver(&self) -> Receiver<Command> {
        self.inner.command_rx.clone()
    }

    /// Hear every event from now on. A slow listener loses events rather than stalling the
    /// player: each subscription buffers 1024.
    pub fn subscribe(&self) -> Receiver<PlayerEvent> {
        let (tx, rx) = bounded(1024);
        self.inner.subscribers.lock().push(tx);
        rx
    }

    /// Run `f` whenever an event is published (e.g. to wake the UI's event loop).
    pub fn on_event(&self, f: impl Fn() + Send + Sync + 'static) {
        self.inner.wakers.lock().push(Arc::new(f));
    }

    pub fn publish(&self, event: PlayerEvent) {
        {
            let mut subs = self.inner.subscribers.lock();
            subs.retain(|s| !matches!(s.try_send(event.clone()), Err(TrySendError::Disconnected(_))));
        }
        let wakers: Vec<Waker> = self.inner.wakers.lock().clone();
        for w in wakers {
            w();
        }
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.inner.snapshot.read().clone()
    }

    pub fn read<R>(&self, f: impl FnOnce(&PlayerSnapshot) -> R) -> R {
        f(&self.inner.snapshot.read())
    }

    /// Player only: change the snapshot. Publish the matching event after.
    pub fn update(&self, f: impl FnOnce(&mut PlayerSnapshot)) {
        f(&mut self.inner.snapshot.write());
    }
}
