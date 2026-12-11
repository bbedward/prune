//! Live provider checks: they hit the real services, so they are `#[ignore]`d.
//! `cargo test -p prune-lyrics --test live -- --ignored --nocapture --test-threads 1`

use std::time::Duration;

use prune_lyrics::{Client, Options, Provider, Request, Sync, default_providers};

fn get_lucky() -> Request {
    Request {
        artist: "Daft Punk".into(),
        title: "Get Lucky".into(),
        album: "Random Access Memories".into(),
        duration: Duration::from_secs(369),
        ..Default::default()
    }
}

fn weird_fishes() -> Request {
    Request {
        artist: "Radiohead".into(),
        title: "Weird Fishes/Arpeggi".into(),
        album: "In Rainbows".into(),
        duration: Duration::from_secs(318),
        video_id: "LUjGtyYEi90".into(),
        ..Default::default()
    }
}

/// One uncached lookup per provider; prints what each answered and returns the ones with lyrics.
async fn survey(name: &str, base: Request, providers: Vec<Provider>) -> Vec<Provider> {
    let client = Client::new(Options::default());
    let mut answered = Vec::new();
    for provider in providers {
        let req = Request { providers: Some(vec![provider.clone()]), ..base.clone() };
        let started = std::time::Instant::now();
        let result = client.lookup(&req).await;
        let took = started.elapsed().as_millis();
        match result {
            Ok(result) => {
                let sync = match result.sync() {
                    Sync::Word => "word",
                    Sync::Line => "line",
                    Sync::None if result.instrumental => "instrumental",
                    Sync::None => "none",
                };
                println!(
                    "{name:<14} {:<13} found={:<5} sync={sync:<5} lines={:<4} voices={} plain_lines={} ({took} ms)",
                    provider.as_str(),
                    result.found,
                    result.synced.len(),
                    result.voices.len(),
                    if result.plain.is_empty() { 0 } else { result.plain.lines().count() },
                );
                if result.found {
                    answered.push(provider);
                }
            }
            Err(e) => println!("{name:<14} {:<13} error: {e} ({took} ms)", provider.as_str()),
        }
    }
    answered
}

#[tokio::test]
#[ignore = "hits the network"]
async fn live_get_lucky() {
    let answered = survey("Get Lucky", get_lucky(), default_providers()).await;
    assert!(!answered.is_empty(), "no provider answered");
}

#[tokio::test]
#[ignore = "hits the network"]
async fn live_weird_fishes() {
    let answered = survey("Weird Fishes", weird_fishes(), default_providers()).await;
    assert!(!answered.is_empty(), "no provider answered");
}

#[tokio::test]
#[ignore = "hits the network"]
async fn live_youtube_music_with_and_without_video_id() {
    let with_id = survey("YTM video id", weird_fishes(), vec![Provider::YOUTUBE_MUSIC]).await;
    let search =
        survey("YTM search", Request { video_id: String::new(), ..weird_fishes() }, vec![Provider::YOUTUBE_MUSIC])
            .await;
    println!("youtube music: by video id {}, by search {}", !with_id.is_empty(), !search.is_empty());
}

#[tokio::test]
#[ignore = "hits the network"]
async fn live_lookup_races_every_provider() {
    let client = Client::new(Options::default());
    for req in [get_lucky(), weird_fishes()] {
        let result = client.lookup(&req).await.unwrap();
        println!(
            "lookup {} – {}: found={} source={} sync={:?} lines={} attribution={:?}",
            req.artist,
            req.title,
            result.found,
            result.source,
            result.sync(),
            result.synced.len(),
            result.attribution.name
        );
        let choices = client.choices(&req).await.unwrap();
        for choice in choices {
            println!("  choice {:<13} sync={:?} problem={:?}", choice.source, choice.sync, choice.problem);
        }
    }
}
