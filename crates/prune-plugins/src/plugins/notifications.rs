//! A desktop notification when a song starts (Pear's `notifications` plugin).
//!
//! Pear notifies when a new song plays and, with "Show notification on unpause", again on every
//! resume. The title is the song (or "Playing"), the body the artist, the icon the cover art.

use crate::api::{Plugin, PluginCx, PluginMeta, SettingSpec};
use crate::plugins::util::{Shutdown, event_stream};
use prune_core::{PlaybackStatus, PlayerEvent, PlayerSnapshot};

/// What a notification says.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    pub body: String,
    pub image: Option<String>,
}

/// Pear's `notify`: title falls back to "Playing", body is the artist, icon the cover.
pub fn note_for(s: &PlayerSnapshot) -> Option<Note> {
    let t = s.track.as_ref()?;
    let artist = t.artist_line();
    if t.title.is_empty() && artist.is_empty() {
        return None;
    }
    let title = if t.title.is_empty() { "Playing".to_owned() } else { t.title.clone() };
    Some(Note { title, body: artist, image: t.art_url(256) })
}

/// When to notify: a song that starts playing and wasn't the last one notified, or any resume
/// with `unpause` on.
#[derive(Debug, Default)]
pub struct Notifier {
    current: Option<String>,
    playing: bool,
}

impl Notifier {
    /// Feed the state after a track or status change; `true` means notify now.
    pub fn should_notify(&mut self, video_id: Option<&str>, status: PlaybackStatus, unpause: bool) -> bool {
        let playing = status == PlaybackStatus::Playing;
        let was_playing = std::mem::replace(&mut self.playing, playing);
        let Some(id) = video_id else { return false };
        if !playing {
            return false;
        }
        let new_song = self.current.as_deref() != Some(id);
        if new_song || (unpause && !was_playing) {
            self.current = Some(id.to_owned());
            return true;
        }
        false
    }
}

#[derive(Default)]
pub struct Notifications {
    stop: Option<Shutdown>,
}

impl Plugin for Notifications {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "notifications",
            name: "Notifications",
            description: "Display a notification when a song starts playing",
            default_enabled: false,
            pear: &["notifications"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        vec![SettingSpec::toggle(
            "unpauseNotification",
            "Show notification on unpause",
            "Also notify when playback resumes, not only on a new song",
            false,
        )]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let stop = Shutdown::new();
        let mut events = event_stream(&cx.hub, &stop);
        let s2 = stop.clone();
        cx.rt.clone().spawn(async move {
            let mut n = Notifier::default();
            // Don't announce what was already playing when the plugin was switched on.
            cx.hub.read(|s| n.should_notify(s.track.as_ref().map(|t| &*t.id), s.status, false));
            loop {
                let ev = tokio::select! {
                    _ = s2.wait() => break,
                    e = events.recv() => match e { Some(e) => e, None => break },
                };
                if !matches!(ev, PlayerEvent::TrackChanged(_) | PlayerEvent::StatusChanged(_)) {
                    continue;
                }
                let unpause = cx.settings.bool("unpauseNotification");
                let note = cx.hub.read(|s| {
                    let id = s.track.as_ref().map(|t| t.id.to_string());
                    n.should_notify(id.as_deref(), s.status, unpause).then(|| note_for(s)).flatten()
                });
                if let Some(note) = note {
                    cx.host.notify(&note.title, &note.body, note.image.as_deref());
                }
            }
        });
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
    }

    /// Settings are read on every event; nothing to restart.
    fn settings_changed(&mut self, _cx: PluginCx) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::util::testing::{MockHost, cx};
    use prune_core::{ArtistRef, Hub, Thumbnail, Track};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn notify_on_new_song_only() {
        let mut n = Notifier::default();
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Paused, false));
        assert!(n.should_notify(Some("a"), PlaybackStatus::Playing, false));
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Playing, false));
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Paused, false));
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Playing, false));
        assert!(n.should_notify(Some("b"), PlaybackStatus::Playing, false));
        assert!(!n.should_notify(None, PlaybackStatus::Stopped, false));
    }

    #[test]
    fn unpause_notifies_on_resume_once() {
        let mut n = Notifier::default();
        assert!(n.should_notify(Some("a"), PlaybackStatus::Playing, true));
        // A second event while still playing isn't a resume.
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Playing, true));
        assert!(!n.should_notify(Some("a"), PlaybackStatus::Paused, true));
        assert!(n.should_notify(Some("a"), PlaybackStatus::Playing, true));
    }

    #[test]
    fn note_text() {
        let mut t = Track::new("a", "");
        t.artists = vec![ArtistRef { id: None, name: "X".into() }, ArtistRef { id: None, name: "Y".into() }];
        t.thumbnails =
            vec![Thumbnail { url: "https://lh3.googleusercontent.com/abc=w60-h60".into(), width: 60, height: 60 }];
        let s = PlayerSnapshot { track: Some(Arc::new(t)), ..Default::default() };
        let n = note_for(&s).unwrap();
        assert_eq!(n.title, "Playing");
        assert_eq!(n.body, "X, Y");
        assert_eq!(n.image.as_deref(), Some("https://lh3.googleusercontent.com/abc=w256-h256-l90-rj"));
        assert!(note_for(&PlayerSnapshot::default()).is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plugin_notifies_on_track_change() {
        let hub = Hub::new();
        let host = MockHost::new();
        let mut p = Notifications::default();
        let pcx = cx(&hub, host.clone(), "notifications", p.settings());
        p.start(pcx).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut t = Track::new("v1", "Song");
        t.artists = vec![ArtistRef { id: None, name: "Artist".into() }];
        let t = Arc::new(t);
        hub.update(|s| {
            s.track = Some(t.clone());
            s.status = PlaybackStatus::Playing;
        });
        hub.publish(PlayerEvent::TrackChanged(Some(t)));
        for _ in 0..100 {
            if !host.notes.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(host.notes.lock().clone(), vec![("Song".to_owned(), "Artist".to_owned(), None)]);
        p.stop();
    }
}
