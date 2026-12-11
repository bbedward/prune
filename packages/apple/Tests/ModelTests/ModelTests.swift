import Foundation
import XCTest
@testable import PruneUI

/// The app's models against what the core really sends and reads: the fixtures are written by
/// `cargo test -p prune-mobile` (crates/prune-mobile/src/fixtures.rs).
final class ModelTests: XCTestCase {
    private func fixture(_ name: String) throws -> Data {
        let url = try XCTUnwrap(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures"), "\(name).json")
        return try Data(contentsOf: url)
    }

    private func event(_ name: String) throws -> CoreEvent {
        try JSONDecoder().decode(CoreEvent.self, from: fixture(name))
    }

    /// A reply's value, decoded as the bridge decodes answers.
    private func reply<Value: Decodable>(_ name: String, as: Value.Type) throws -> Value {
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: fixture(name)) as? [String: Any])
        XCTAssertEqual(object["type"] as? String, "reply")
        let value = try JSONSerialization.data(withJSONObject: object["value"] ?? NSNull(), options: [.fragmentsAllowed])
        return try JSONDecoder().decode(Value.self, from: value)
    }

    func testTheStateDecodesAndItsClockMovesOn() throws {
        guard case .state(let state) = try event("state") else { return XCTFail("not a state") }
        XCTAssertEqual(state.status, .playing)
        XCTAssertEqual(state.repeat, .all)
        XCTAssertTrue(state.shuffle)
        XCTAssertEqual(state.queue.count, 2)
        XCTAssertEqual(state.queueIndex, 0)
        XCTAssertEqual(state.track?.title, "A Song")
        XCTAssertEqual(state.track?.artists.last?.id, nil)
        XCTAssertEqual(state.track?.like, .like)
        XCTAssertEqual(state.track?.viewCount, 1_234_567)
        XCTAssertEqual(state.queue[1].kind, .video)
        XCTAssertNil(state.queue[1].album)
        XCTAssertEqual(state.artUrl, "https://lh3.googleusercontent.com/art=w544-h544-l90-rj")

        let sampled = Date(timeIntervalSince1970: state.sampledAtMs / 1000)
        XCTAssertEqual(state.position(at: sampled), 12.25, accuracy: 0.0001)
        XCTAssertEqual(state.position(at: sampled.addingTimeInterval(2)), 14.25, accuracy: 0.0001)
        XCTAssertEqual(state.position(at: sampled.addingTimeInterval(10_000)), 215.5, accuracy: 0.0001)

        guard case .state(let stopped) = try event("state_stopped") else { return XCTFail("not a state") }
        XCTAssertNil(stopped.track)
        XCTAssertEqual(stopped.error, "Couldn't play")
        XCTAssertEqual(stopped.position(at: Date()), 0)
    }

    func testTheSmallEventsDecode() throws {
        guard case .seeked(let position) = try event("seeked") else { return XCTFail("not seeked") }
        XCTAssertEqual(position, 42.5)
        guard case .toast(let message) = try event("toast") else { return XCTFail("not a toast") }
        XCTAssertEqual(message, "Added to the queue")
        guard case .trackEnded(let id) = try event("track_ended") else { return XCTFail("not track_ended") }
        XCTAssertEqual(id, "dQw4w9WgXcQ")
    }

    func testWordSyncedLyricsKeepTheirWordsVoicesAndBackingVocals() throws {
        guard case .lyrics(let id, let result) = try event("lyrics_words") else { return XCTFail("not lyrics") }
        XCTAssertEqual(id, "dQw4w9WgXcQ")
        XCTAssertTrue(result.found)
        XCTAssertTrue(result.isWordSynced)
        XCTAssertEqual(result.source, "unison")
        XCTAssertEqual(result.attribution?.name, "A provider")
        XCTAssertEqual(result.synced.count, 3)
        let lead = result.synced[0]
        XCTAssertEqual(lead.start, 1.5)
        XCTAssertEqual(lead.end, 4.25)
        XCTAssertEqual(lead.words.map(\.text).joined(), lead.text)
        XCTAssertEqual(lead.voice, "v1")
        XCTAssertFalse(lead.background)
        let backing = result.synced[1]
        XCTAssertTrue(backing.background)
        XCTAssertEqual(backing.group, lead.group)
        XCTAssertEqual(result.voices["v2"]?.name, "Duet")
        XCTAssertEqual(result.voices["v2"]?.kind, "person")
        XCTAssertEqual(result.voiceOrder, ["v1", "v2"])
    }

    func testLineSyncedPlainAndMissingLyricsDecode() throws {
        guard case .lyrics(_, let lines) = try event("lyrics_lines") else { return XCTFail("not lyrics") }
        XCTAssertEqual(lines.synced.map(\.text), ["A line", "Another line"])
        XCTAssertFalse(lines.isWordSynced)
        guard case .lyrics(_, let plain) = try event("lyrics_plain") else { return XCTFail("not lyrics") }
        XCTAssertTrue(plain.synced.isEmpty)
        XCTAssertEqual(plain.plain, "Just words\nNo timing")
        guard case .lyrics(_, let missing) = try event("lyrics_missing") else { return XCTFail("not lyrics") }
        XCTAssertFalse(missing.found)
        XCTAssertEqual(missing.error, "timed out")
    }

    func testTheRepliesDecode() throws {
        let home = try reply("reply_home", as: Feed.self)
        XCTAssertEqual(home.shelves.first?.items.map(\.id), [
            "track:dQw4w9WgXcQ", "track:bareVideo01", "album:MPREb_album", "artist:UCartist", "playlist:VLPLlist",
        ])
        let explore = try reply("reply_explore", as: Explore.self)
        XCTAssertEqual(explore.moods.first?.color, 0xFF33_6699)
        XCTAssertEqual(explore.newAlbums.first?.year, 2024)
        let search = try reply("reply_search", as: SearchResults.self)
        XCTAssertEqual(search.top?.id, "artist:UCartist")
        XCTAssertEqual(search.correctedQuery, "a song")
        XCTAssertEqual(try reply("reply_suggestions", as: [String].self), ["a song", "a song live"])
        let album = try reply("reply_album", as: Album.self)
        XCTAssertEqual(album.playlistId, "OLAK5uy_album")
        XCTAssertEqual(album.tracks.count, 2)
        let artist = try reply("reply_artist", as: Artist.self)
        XCTAssertEqual(artist.topTracks.count, 1)
        XCTAssertEqual(artist.radioId, "RDartist")
        let playlist = try reply("reply_playlist", as: Playlist.self)
        XCTAssertEqual(playlist.summary.trackCount, 42)
        XCTAssertEqual(try reply("reply_account", as: Account?.self)?.handle, "@someone")
        XCTAssertNil(try reply("reply_account_signed_out", as: Account?.self))
        let library = try reply("reply_library", as: Library.self)
        XCTAssertTrue(library.signedIn)
        XCTAssertEqual(library.liked.count, 1)
        XCTAssertFalse(try reply("reply_library_signed_out", as: Library.self).signedIn)
        XCTAssertEqual(try reply("reply_settings", as: SavedSettings.self), SavedSettings(quality: "high", equalizer: "bass"))
        XCTAssertEqual(try reply("reply_mood", as: [Shelf].self).first?.items.first?.id, "playlist:VLPLlist")
        _ = try reply("reply_player", as: Nothing.self)
    }

    func testThumbnailsAreAskedForAtTheirSize() {
        let thumbnails = [
            Thumbnail(url: "https://lh3.googleusercontent.com/art=w60-h60-l90-rj", width: 60, height: 60),
            Thumbnail(url: "https://lh3.googleusercontent.com/art=w544-h544-l90-rj", width: 544, height: 544),
        ]
        XCTAssertEqual(thumbnails.url(size: 120)?.absoluteString, "https://lh3.googleusercontent.com/art=w120-h120-l90-rj")
        XCTAssertNil([Thumbnail]().url(size: 120))
    }

    /// JSON with the nulls taken out: Rust writes `null` where Swift leaves a key out.
    private func normalized(_ value: Any) -> Any {
        if let object = value as? [String: Any] {
            return object.filter { !($0.value is NSNull) }.mapValues(normalized)
        }
        if let array = value as? [Any] { return array.map(normalized) }
        return value
    }

    private func json(_ value: some Encodable) throws -> Any {
        try JSONSerialization.jsonObject(with: JSONEncoder().encode(value), options: [.fragmentsAllowed])
    }

    func testPlayerCommandsEncodeAsTheCoreReadsThem() throws {
        guard case .state(let state) = try event("state"), let track = state.track else { return XCTFail("no track") }
        let bare = state.queue[1]
        let commands: [PlayerCommand] = [
            .playPause, .next, .previous, .seek(12.5), .setVolume(0.5), .toggleShuffle, .cycleRepeat, .setRepeat(.one),
            .playTracks([track, bare], start: 1, source: .album("MPREb_album")),
            .playTracks([track], start: 0, source: .none),
            .playRadio(track), .enqueue([track]), .playNext([track]), .jumpTo(3), .removeFromQueue(1),
            .moveInQueue(from: 2, to: 0), .setLike(.dislike), .toggleLike, .toggleDislike,
        ]
        let expected = try XCTUnwrap(JSONSerialization.jsonObject(with: fixture("commands")) as? [Any])
        XCTAssertEqual(commands.count, expected.count)
        for (command, rust) in zip(commands, expected) {
            let swift = try json(command)
            XCTAssertEqual(normalized(swift) as? NSObject, normalized(rust) as? NSObject, "\(command)")
        }
    }

    func testEnvelopesAreWhatTheCoreReads() throws {
        let envelopes: [[String: Any]] = [
            CoreBridge.envelope(id: 1, type: "home", fields: [:]),
            CoreBridge.envelope(id: 2, type: "search", fields: ["query": "a song"]),
            CoreBridge.envelope(id: 3, type: "album", fields: ["id": "MPREb_album"]),
            CoreBridge.envelope(id: 4, type: "sign_in", fields: ["cookie_header": "SID=a; HSID=b"]),
            CoreBridge.envelope(id: 5, type: "set_quality", fields: ["quality": "high"]),
            CoreBridge.envelope(id: 6, type: "set_equalizer", fields: ["preset": "bass"]),
            CoreBridge.envelope(id: 7, type: "player", fields: ["command": CoreBridge.object(PlayerCommand.seek(12.5))]),
            CoreBridge.envelope(id: 8, type: "foreground", fields: ["foreground": false]),
            CoreBridge.envelope(id: 9, type: "mood", fields: ["id": "mood"]),
            CoreBridge.envelope(id: 10, type: "settings", fields: [:]),
        ]
        let expected = try XCTUnwrap(JSONSerialization.jsonObject(with: fixture("envelopes")) as? [Any])
        XCTAssertEqual(envelopes.count, expected.count)
        for (swift, rust) in zip(envelopes, expected) {
            let roundTripped = try JSONSerialization.jsonObject(with: JSONSerialization.data(withJSONObject: swift))
            XCTAssertEqual(roundTripped as? NSObject, rust as? NSObject)
        }
    }
}
