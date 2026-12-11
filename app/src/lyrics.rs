//! Dank lyrics (prune-lyrics): fetched on every track change, drawn by its own view.

use crate::inbox::Msg;
use crate::state::App;
use prune_core::Track;
use prune_lyrics::ui::{Accents, LyricsView, LyricsViewOptions, LyricsViewState};
use prune_lyrics::{Client, Options, Provider, Request};
use rune::{El, Tx};
use rune_kit::Kit;
use std::sync::Arc;
use std::time::Duration;

pub fn client() -> Client {
    Client::new(Options {
        cache_dir: Some(prune_core::cache_dir().join("lyrics")),
        user_agent: format!("Prune/{} (+https://prune.eat)", crate::VERSION),
        ..Default::default()
    })
}

pub fn view_state() -> LyricsViewState {
    LyricsViewState::new(LyricsViewOptions::default())
}

fn request(t: &Track, duration: Option<f64>) -> Request {
    Request {
        title: t.title.clone(),
        artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        album: t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        duration: Duration::from_secs_f64(duration.or(t.duration).unwrap_or(0.0).max(0.0)),
        video_id: t.id.to_string(),
        ..Default::default()
    }
}

/// Call when the playing track (or what we know about it) changes.
pub fn track_changed(s: &mut App) {
    let Some(t) = s.snap.track.clone() else { return };
    if t.title.is_empty() {
        return; // metadata still on its way
    }
    let key = format!("{}\n{}", t.id, t.title);
    if s.lyrics_key.as_deref() == Some(key.as_str()) {
        return;
    }
    s.lyrics_key = Some(key.clone());
    let duration = s.snap.duration();
    s.lyrics_view.set_track(key.clone(), duration.unwrap_or(0.0));
    s.lyrics_view.set_choices(None, None);
    lookup(s, &t, duration, key);
}

fn lookup(s: &App, t: &Arc<Track>, duration: Option<f64>, key: String) {
    let Some(inbox) = s.inbox.clone() else { return };
    if s.sv.demo {
        inbox.send(Msg::LyricsResult(key, Ok(crate::demo::lyrics(duration.unwrap_or(0.0)))));
        return;
    }
    let client = s.lyrics_client.clone();
    let req = request(t, duration);
    s.sv.rt.spawn(async move {
        let r = client.lookup(&req).await.map_err(|e| e.to_string());
        inbox.send(Msg::LyricsResult(key, r));
    });
}

pub fn landed(s: &mut App, key: String, r: Result<prune_lyrics::LyricsResult, String>) {
    if s.lyrics_key.as_deref() != Some(key.as_str()) {
        return;
    }
    match &r {
        Ok(res) => s.lyrics_view.set_result(Ok(res)),
        Err(e) => s.lyrics_view.set_result(Err(e.clone())),
    }
}

/// Colours the lyrics from the cover art once its pixels are here.
pub fn accents(s: &mut App, rgba: &[u8], w: u32, h: u32) {
    // The panel takes the cover's colour too: a deep tint of its average, so the lyrics sit in
    // the album's light rather than on grey.
    let mut options = s.lyrics_view.options().clone();
    options.palette.background = tint(rgba, options.palette.light);
    let palette = options.palette;
    s.lyrics_view.set_options(options);
    s.lyrics_view.set_accents(Accents::from_art(&palette, rgba, w, h));
}

/// A dark (or, in light mode, pale) version of the cover's saturated average, in OKLab.
fn tint(rgba: &[u8], light: bool) -> rune::Color {
    let (mut r, mut g, mut b, mut n) = (0f32, 0f32, 0f32, 0f32);
    for px in rgba.as_chunks::<4>().0 {
        let [pr, pg, pb] = [px[0], px[1], px[2]].map(|v| f32::from(v) / 255.0);
        let w = (pr.max(pg).max(pb) - pr.min(pg).min(pb)) + 0.05;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        n += w;
    }
    let hex = format!("#{:02x}{:02x}{:02x}", (r / n * 255.0) as u8, (g / n * 255.0) as u8, (b / n * 255.0) as u8);
    let avg = rune_core::color::hex(&hex).unwrap_or(rune::Color::BLACK);
    let [_, a, bb, _] = avg.to_oklab();
    let l = if light { 0.96 } else { 0.2 };
    rune::Color::from_oklab_mapped([l, a * 0.32, bb * 0.32, 1.0])
}

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    LyricsView::new(|s: &mut App| &mut s.lyrics_view)
        .on_seek(|s: &mut App, secs, _: &mut Tx| s.send(prune_core::Command::Seek(secs)))
        .on_retry(|s: &mut App, _: &mut Tx| {
            s.lyrics_key = None;
            track_changed(s);
        })
        .on_sources(
            |s: &mut App, _: &mut Tx| {
                let (Some(t), Some(inbox)) = (s.snap.track.clone(), s.inbox.clone()) else { return };
                let client = s.lyrics_client.clone();
                let req = request(&t, s.snap.duration());
                let key = s.lyrics_key.clone().unwrap_or_default();
                s.sv.rt.spawn(async move {
                    if let Ok(list) = client.choices(&req).await {
                        let chosen = client.chosen(&req);
                        inbox.send(Msg::LyricsChoices(key, list, chosen));
                    }
                });
            },
            |s: &mut App, source: Provider, _: &mut Tx| {
                let Some(t) = s.snap.track.clone() else { return };
                let req = request(&t, s.snap.duration());
                let _ = s.lyrics_client.choose(&req, &source);
                let key = s.lyrics_key.clone().unwrap_or_default();
                lookup(s, &t, s.snap.duration(), key);
            },
        )
        .build(&s.lyrics_view, k, layer)
}
