//! The JSON the apps send, pinned in `fixtures/commands.json`: every player command as
//! `prune_core::Command` serializes it, and every envelope the apps build. The Android app's
//! `CommandsTest` compares what it builds with the same file.

use prune_core::{Command, LikeStatus, QueueSource, RepeatMode, Track};
use prune_mobile::Envelope;
use serde_json::Value;

fn fixture() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/commands.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn commands(track: &Track) -> Vec<(&'static str, Command)> {
    vec![
        ("play", Command::Play),
        ("pause", Command::Pause),
        ("play_pause", Command::PlayPause),
        ("stop", Command::Stop),
        ("next", Command::Next),
        ("previous", Command::Previous),
        ("seek", Command::Seek(12.5)),
        ("set_volume", Command::SetVolume(0.25)),
        ("toggle_shuffle", Command::ToggleShuffle),
        ("set_shuffle", Command::SetShuffle(true)),
        ("cycle_repeat", Command::CycleRepeat),
        ("set_repeat", Command::SetRepeat(RepeatMode::One)),
        (
            "play_tracks",
            Command::PlayTracks {
                tracks: vec![track.clone()],
                start: 0,
                source: QueueSource::Album("MPREb_album".into()),
            },
        ),
        (
            "play_tracks_unsourced",
            Command::PlayTracks { tracks: vec![track.clone()], start: 0, source: QueueSource::None },
        ),
        ("play_radio", Command::PlayRadio(track.clone())),
        ("enqueue", Command::Enqueue(vec![track.clone()])),
        ("play_next", Command::PlayNext(vec![track.clone()])),
        ("jump_to", Command::JumpTo(3)),
        ("remove_from_queue", Command::RemoveFromQueue(2)),
        ("move_in_queue", Command::MoveInQueue { from: 1, to: 4 }),
        ("clear_queue", Command::ClearQueue),
        ("set_like", Command::SetLike(LikeStatus::Like)),
        ("toggle_like", Command::ToggleLike),
        ("toggle_dislike", Command::ToggleDislike),
    ]
}

#[test]
fn player_commands_match_the_fixture() {
    let fixture = fixture();
    let track: Track = serde_json::from_value(fixture["track"].clone()).unwrap();
    let pinned = fixture["player"].as_object().unwrap();
    let commands = commands(&track);
    assert_eq!(pinned.len(), commands.len(), "every pinned command is built here");
    for (name, command) in commands {
        assert_eq!(serde_json::to_value(&command).unwrap(), pinned[name], "{name}");
        assert_eq!(serde_json::from_value::<Command>(pinned[name].clone()).unwrap(), command, "{name}");
    }
}

#[test]
fn every_envelope_parses() {
    let fixture = fixture();
    for (name, envelope) in fixture["envelopes"].as_object().unwrap() {
        let parsed = serde_json::from_value::<Envelope>(envelope.clone());
        assert!(parsed.is_ok(), "{name}: {parsed:?}");
    }
}
