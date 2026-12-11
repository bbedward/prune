//! Picking a source other than the ranking's winner. Ported from `choice.go`.

use std::path::PathBuf;

use crate::cache::{sha256_hex, track_identity};
use crate::markup::strip_markup;
use crate::types::{Choice, LyricsResult, Request};

pub(crate) fn choice_of(result: &LyricsResult) -> Choice {
    let mut attribution = result.attribution.clone();
    attribution.name = strip_markup(&attribution.name);
    attribution.text = strip_markup(&attribution.text);
    attribution.contributor = strip_markup(&attribution.contributor);
    Choice {
        source: result.source.clone(),
        attribution,
        sync: result.lyrics.sync(),
        instrumental: result.lyrics.instrumental,
        problem: None,
    }
}

/// Not keyed by the cache version and not a .json file, so a cache format bump and pruning both
/// leave choices alone.
pub(crate) fn choice_path(cache_dir: Option<&std::path::Path>, req: &Request) -> Option<PathBuf> {
    let dir = cache_dir?;
    if req.artist.is_empty() || req.title.is_empty() {
        return None;
    }
    let key = sha256_hex(&format!("lyrics/choice\n{}", track_identity(req)));
    Some(dir.join("choices").join(&key[..2]).join(key))
}

#[cfg(test)]
mod tests {
    use crate::client::tests::{isolate, stub, track_with_sidecar};
    use crate::types::{Choice, Line, Lyrics, Problem, Provider, Request, Sync, Word};
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn choices_list_every_source_with_lyrics() {
        let client = isolate();
        let grace = client.sync_grace();
        stub(
            &client,
            Arc::new(move |provider, _| {
                Box::pin(async move {
                    match provider.as_str() {
                        "betterlyrics" => Ok(Lyrics {
                            synced: vec![Line {
                                start: 1.0,
                                text: "word".into(),
                                words: vec![Word { start: 1.0, end: 0.0, text: "word".into() }],
                                ..Default::default()
                            }],
                            ..Default::default()
                        }),
                        "kugou" => Ok(Lyrics {
                            synced: vec![Line { start: 1.0, text: "another cut".into(), ..Default::default() }],
                            duration_ms: 190_000,
                            ..Default::default()
                        }),
                        "lrclib" => {
                            tokio::time::sleep(grace * 20).await;
                            Ok(Lyrics { plain: "slower than the lookup grace".into(), ..Default::default() })
                        }
                        _ => Err(crate::Error::NotFound),
                    }
                })
            }),
        );
        let dir = tempfile::tempdir().unwrap();
        let req = Request {
            artist: "Artist".into(),
            title: "Track".into(),
            duration: Duration::from_secs(200),
            file_url: track_with_sidecar(dir.path()),
            providers: Some(vec![Provider::BETTER_LYRICS, Provider::KUGOU, Provider::UNISON, Provider::LRCLIB]),
            ..Default::default()
        };
        let choices = client.choices(&req).await.unwrap();
        let attribution = |p: &Provider| client.source_attribution(p);
        let want = vec![
            Choice {
                source: Provider::SIDECAR,
                attribution: Default::default(),
                sync: Sync::Line,
                instrumental: false,
                problem: None,
            },
            Choice {
                source: Provider::BETTER_LYRICS,
                attribution: attribution(&Provider::BETTER_LYRICS),
                sync: Sync::Word,
                instrumental: false,
                problem: None,
            },
            Choice {
                source: Provider::KUGOU,
                attribution: attribution(&Provider::KUGOU),
                sync: Sync::Line,
                instrumental: false,
                problem: Some(Problem::Length),
            },
            Choice {
                source: Provider::LRCLIB,
                attribution: attribution(&Provider::LRCLIB),
                sync: Sync::None,
                instrumental: false,
                problem: None,
            },
        ];
        assert_eq!(choices, want);
    }

    #[tokio::test]
    async fn chosen_source_outranks_sidecar_and_ranking() {
        let client = isolate();
        stub(
            &client,
            Arc::new(|provider, _| {
                Box::pin(async move {
                    match provider.as_str() {
                        "betterlyrics" => Ok(Lyrics {
                            synced: vec![Line { start: 1.0, text: "ranked first".into(), ..Default::default() }],
                            ..Default::default()
                        }),
                        "lrclib" => Ok(Lyrics { plain: "ranked last".into(), ..Default::default() }),
                        _ => Err(crate::Error::NotFound),
                    }
                })
            }),
        );
        let dir = tempfile::tempdir().unwrap();
        let req = Request {
            artist: "Artist".into(),
            title: "Track".into(),
            file_url: track_with_sidecar(dir.path()),
            providers: Some(vec![Provider::BETTER_LYRICS, Provider::KUGOU, Provider::LRCLIB]),
            ..Default::default()
        };
        let mut streamed = req.clone();
        streamed.file_url.clear();
        let empty = Provider::default();
        let steps = [
            ("no choice keeps the sidecar", &empty, &req, Provider::SIDECAR),
            ("chosen provider beats the sidecar", &Provider::LRCLIB, &req, Provider::LRCLIB),
            ("chosen provider beats the ranking", &Provider::LRCLIB, &streamed, Provider::LRCLIB),
            ("chosen provider without lyrics falls back", &Provider::KUGOU, &req, Provider::SIDECAR),
            ("chosen sidecar that is gone falls back", &Provider::SIDECAR, &streamed, Provider::BETTER_LYRICS),
            ("cleared choice returns to the ranking", &empty, &streamed, Provider::BETTER_LYRICS),
        ];
        for (name, choose, lookup, want) in steps {
            client.choose(&req, choose).unwrap();
            let result = client.lookup(lookup).await.unwrap();
            assert_eq!(result.source, want, "{name}");
        }
        client.choose(&req, &Provider::LRCLIB).unwrap();
        streamed.providers = Some(vec![Provider::BETTER_LYRICS]);
        let result = client.lookup(&streamed).await.unwrap();
        assert_eq!(result.source, Provider::BETTER_LYRICS, "a choice outside the requested providers was used");
    }
}
