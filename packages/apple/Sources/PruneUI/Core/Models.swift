import Foundation

// The core's model (crates/prune-core/src/model.rs and prune-ytm's pages) as it crosses the FFI.
// Tracks go back to the core in player commands, so they encode to exactly what they decoded from.

struct Thumbnail: Codable, Hashable {
    var url: String
    var width: Int
    var height: Int
}

extension [Thumbnail] {
    /// The smallest thumbnail at least `size` pixels wide, else the largest, asked for at `size`
    /// (YouTube Music serves `=wN-hN` sized images; prune-core's `resize_thumbnail_url`).
    func url(size: Int) -> URL? {
        let wide = filter { $0.width >= size }.min { $0.width < $1.width }
        guard let thumbnail = wide ?? self.max(by: { $0.width < $1.width }) else { return nil }
        var url = thumbnail.url
        if let range = url.range(of: "=w", options: .backwards),
           url.contains("googleusercontent.com") || url.contains("ggpht.com") {
            url = String(url[..<range.lowerBound]) + "=w\(size)-h\(size)-l90-rj"
        }
        return URL(string: url)
    }
}

struct ArtistRef: Codable, Hashable {
    var id: String?
    var name: String
}

struct AlbumRef: Codable, Hashable {
    var id: String
    var name: String
}

enum TrackKind: String, Codable {
    case song = "Song"
    case video = "Video"
    case episode = "Episode"
}

enum LikeStatus: String, Codable {
    case like = "Like"
    case dislike = "Dislike"
    case indifferent = "Indifferent"
}

struct Track: Codable, Hashable, Identifiable {
    var id: String
    var title: String
    var artists: [ArtistRef]
    var album: AlbumRef?
    /// Seconds, when YouTube said.
    var duration: Double?
    var thumbnails: [Thumbnail]
    var kind: TrackKind
    var explicit: Bool
    var like: LikeStatus
    var viewCount: UInt64?
    var loudnessDb: Float?

    enum CodingKeys: String, CodingKey {
        case id, title, artists, album, duration, thumbnails, kind, explicit, like
        case viewCount = "view_count"
        case loudnessDb = "loudness_db"
    }

    var artistLine: String { artists.map(\.name).joined(separator: ", ") }

    /// The artists, then the album, for a row's second line.
    var subtitle: String {
        [artistLine, album?.name].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    func art(_ size: Int) -> URL? { thumbnails.url(size: size) }
}

struct AlbumSummary: Codable, Hashable, Identifiable {
    var id: String
    var name: String
    var artists: [ArtistRef]
    var year: Int?
    var thumbnails: [Thumbnail]
    var kind: String

    var subtitle: String {
        [kind, artists.map(\.name).joined(separator: ", "), year.map(String.init)]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

struct Album: Codable, Hashable {
    var summary: AlbumSummary
    var description: String?
    var tracks: [Track]
    var playlistId: String?

    enum CodingKeys: String, CodingKey {
        case summary, description, tracks
        case playlistId = "playlist_id"
    }
}

struct ArtistSummary: Codable, Hashable, Identifiable {
    var id: String
    var name: String
    var thumbnails: [Thumbnail]
    var subscribers: String?
}

struct Artist: Codable, Hashable {
    var summary: ArtistSummary
    var description: String?
    var topTracks: [Track]
    var albums: [AlbumSummary]
    var singles: [AlbumSummary]
    var related: [ArtistSummary]
    var radioId: String?
    var shuffleId: String?

    enum CodingKeys: String, CodingKey {
        case summary, description, albums, singles, related
        case topTracks = "top_tracks"
        case radioId = "radio_id"
        case shuffleId = "shuffle_id"
    }
}

struct PlaylistSummary: Codable, Hashable, Identifiable {
    var id: String
    var name: String
    var author: String?
    var trackCount: UInt64?
    var thumbnails: [Thumbnail]

    enum CodingKeys: String, CodingKey {
        case id, name, author, thumbnails
        case trackCount = "track_count"
    }

    var subtitle: String {
        [author, trackCount.map { "\($0) songs" }].compactMap { $0 }.joined(separator: " · ")
    }
}

struct Playlist: Codable, Hashable {
    var summary: PlaylistSummary
    var description: String?
    var tracks: [Track]
    var continuation: String?
}

/// One thing on a shelf or in search results: serde's externally tagged `Item`.
enum Item: Codable, Hashable, Identifiable {
    case track(Track)
    case album(AlbumSummary)
    case artist(ArtistSummary)
    case playlist(PlaylistSummary)

    private enum CodingKeys: String, CodingKey {
        case track = "Track"
        case album = "Album"
        case artist = "Artist"
        case playlist = "Playlist"
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        guard let key = container.allKeys.first else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "An empty item"))
        }
        switch key {
        case .track: self = .track(try container.decode(Track.self, forKey: key))
        case .album: self = .album(try container.decode(AlbumSummary.self, forKey: key))
        case .artist: self = .artist(try container.decode(ArtistSummary.self, forKey: key))
        case .playlist: self = .playlist(try container.decode(PlaylistSummary.self, forKey: key))
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .track(let t): try container.encode(t, forKey: .track)
        case .album(let a): try container.encode(a, forKey: .album)
        case .artist(let a): try container.encode(a, forKey: .artist)
        case .playlist(let p): try container.encode(p, forKey: .playlist)
        }
    }

    var id: String {
        switch self {
        case .track(let t): "track:\(t.id)"
        case .album(let a): "album:\(a.id)"
        case .artist(let a): "artist:\(a.id)"
        case .playlist(let p): "playlist:\(p.id)"
        }
    }

    var title: String {
        switch self {
        case .track(let t): t.title
        case .album(let a): a.name
        case .artist(let a): a.name
        case .playlist(let p): p.name
        }
    }

    var subtitle: String {
        switch self {
        case .track(let t): t.artistLine
        case .album(let a): a.subtitle
        case .artist(let a): a.subscribers.map { "\($0) subscribers" } ?? "Artist"
        case .playlist(let p): p.subtitle
        }
    }

    var thumbnails: [Thumbnail] {
        switch self {
        case .track(let t): t.thumbnails
        case .album(let a): a.thumbnails
        case .artist(let a): a.thumbnails
        case .playlist(let p): p.thumbnails
        }
    }
}

struct Shelf: Codable, Hashable {
    var title: String
    var items: [Item]
}

/// The `home` reply.
struct Feed: Codable, Hashable {
    var shelves: [Shelf]
    var continuation: String?
}

struct Mood: Codable, Hashable, Identifiable {
    var id: String
    var name: String
    /// 0xAARRGGBB.
    var color: UInt32
}

/// The `explore` reply.
struct Explore: Codable, Hashable {
    var charts: [Shelf]
    var newAlbums: [AlbumSummary]
    var newVideos: [Track]
    var moods: [Mood]
    var genres: [Mood]

    enum CodingKeys: String, CodingKey {
        case charts, moods, genres
        case newAlbums = "new_albums"
        case newVideos = "new_videos"
    }
}

/// The `search` reply.
struct SearchResults: Codable, Hashable {
    var top: Item?
    var tracks: [Track]
    var videos: [Track]
    var albums: [AlbumSummary]
    var artists: [ArtistSummary]
    var playlists: [PlaylistSummary]
    var correctedQuery: String?

    enum CodingKeys: String, CodingKey {
        case top, tracks, videos, albums, artists, playlists
        case correctedQuery = "corrected_query"
    }
}

/// The `account` reply, when signed in.
struct Account: Codable, Hashable {
    var name: String
    var handle: String?
    var avatarUrl: String?

    enum CodingKeys: String, CodingKey {
        case name, handle
        case avatarUrl = "avatar_url"
    }
}

/// The `library` reply. Signed out, only `signedIn` is there.
struct Library: Codable, Hashable {
    var signedIn: Bool
    var playlists: [PlaylistSummary]
    var albums: [AlbumSummary]
    var artists: [ArtistSummary]
    var liked: [Track]
    var history: [Track]

    enum CodingKeys: String, CodingKey {
        case playlists, albums, artists, liked, history
        case signedIn = "signed_in"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        signedIn = try c.decode(Bool.self, forKey: .signedIn)
        playlists = try c.decodeIfPresent([PlaylistSummary].self, forKey: .playlists) ?? []
        albums = try c.decodeIfPresent([AlbumSummary].self, forKey: .albums) ?? []
        artists = try c.decodeIfPresent([ArtistSummary].self, forKey: .artists) ?? []
        liked = try c.decodeIfPresent([Track].self, forKey: .liked) ?? []
        history = try c.decodeIfPresent([Track].self, forKey: .history) ?? []
    }
}

/// The `settings` reply: "best", "high" or "low", and an equalizer preset or "flat".
struct SavedSettings: Codable, Hashable {
    var quality: String
    var equalizer: String
}

enum PlaybackStatus: String, Codable {
    case stopped = "Stopped"
    case playing = "Playing"
    case paused = "Paused"
}

enum RepeatMode: String, Codable {
    case none = "None"
    case all = "All"
    case one = "One"
}

/// The player's state (`api::State`). The position is a sample: while `rate` > 0 it moves on
/// from `sampledAtMs` at `rate` seconds per second.
struct PlayerState: Codable, Hashable {
    var status: PlaybackStatus
    var track: Track?
    var position: Double
    var rate: Double
    var sampledAtMs: Double
    var duration: Double?
    var volume: Float
    var muted: Bool
    var shuffle: Bool
    var `repeat`: RepeatMode
    var buffering: Bool
    var queue: [Track]
    var queueIndex: Int?
    var canNext: Bool
    var canPrevious: Bool
    var error: String?
    var artUrl: String?

    enum CodingKeys: String, CodingKey {
        case status, track, position, rate, duration, volume, muted, shuffle, `repeat`, buffering, queue, error
        case sampledAtMs = "sampled_at_ms"
        case queueIndex = "queue_index"
        case canNext = "can_next"
        case canPrevious = "can_previous"
        case artUrl = "art_url"
    }

    var isPlaying: Bool { status == .playing }

    /// Seconds into the track at `date`.
    func position(at date: Date) -> Double {
        let elapsed = rate > 0 ? max(0, date.timeIntervalSince1970 * 1000 - sampledAtMs) / 1000 * rate : 0
        let position = max(0, self.position + elapsed)
        guard let duration, duration > 0 else { return position }
        return min(position, duration)
    }
}

/// Where a queue came from, so radio can carry it on (`QueueSource`).
enum QueueSource: Encodable, Hashable {
    case none
    case album(String)
    case playlist(String)
    case artist(String)
    case search(String)
    case radio(String)

    private struct Key: CodingKey {
        var stringValue: String
        var intValue: Int? { nil }
        init(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { nil }
    }

    func encode(to encoder: Encoder) throws {
        let tagged: (String, String)
        switch self {
        case .none:
            var container = encoder.singleValueContainer()
            try container.encode("None")
            return
        case .album(let id): tagged = ("Album", id)
        case .playlist(let id): tagged = ("Playlist", id)
        case .artist(let id): tagged = ("Artist", id)
        case .search(let query): tagged = ("Search", query)
        case .radio(let id): tagged = ("Radio", id)
        }
        var container = encoder.container(keyedBy: Key.self)
        try container.encode(tagged.1, forKey: Key(stringValue: tagged.0))
    }
}

/// What the player is asked to do (`prune_core::Command`: `{"type": …, "value": …}`).
enum PlayerCommand: Encodable, Hashable {
    case play, pause, playPause, stop, next, previous
    case seek(Double)
    case seekBy(Double)
    case setVolume(Float)
    case setMuted(Bool)
    case toggleMute
    case setRate(Float)
    case setShuffle(Bool)
    case toggleShuffle
    case setRepeat(RepeatMode)
    case cycleRepeat
    case playTracks([Track], start: Int, source: QueueSource)
    case playRadio(Track)
    case enqueue([Track])
    case playNext([Track])
    case jumpTo(Int)
    case removeFromQueue(Int)
    case moveInQueue(from: Int, to: Int)
    case clearQueue
    case setLike(LikeStatus)
    case toggleLike
    case toggleDislike

    private enum CodingKeys: String, CodingKey {
        case type, value
    }

    private struct PlayTracks: Encodable {
        var tracks: [Track]
        var start: Int
        var source: QueueSource
    }

    private struct Move: Encodable {
        var from: Int
        var to: Int
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .play: try c.encode("play", forKey: .type)
        case .pause: try c.encode("pause", forKey: .type)
        case .playPause: try c.encode("play_pause", forKey: .type)
        case .stop: try c.encode("stop", forKey: .type)
        case .next: try c.encode("next", forKey: .type)
        case .previous: try c.encode("previous", forKey: .type)
        case .seek(let s):
            try c.encode("seek", forKey: .type)
            try c.encode(s, forKey: .value)
        case .seekBy(let s):
            try c.encode("seek_by", forKey: .type)
            try c.encode(s, forKey: .value)
        case .setVolume(let v):
            try c.encode("set_volume", forKey: .type)
            try c.encode(v, forKey: .value)
        case .setMuted(let m):
            try c.encode("set_muted", forKey: .type)
            try c.encode(m, forKey: .value)
        case .toggleMute: try c.encode("toggle_mute", forKey: .type)
        case .setRate(let r):
            try c.encode("set_rate", forKey: .type)
            try c.encode(r, forKey: .value)
        case .setShuffle(let s):
            try c.encode("set_shuffle", forKey: .type)
            try c.encode(s, forKey: .value)
        case .toggleShuffle: try c.encode("toggle_shuffle", forKey: .type)
        case .setRepeat(let r):
            try c.encode("set_repeat", forKey: .type)
            try c.encode(r, forKey: .value)
        case .cycleRepeat: try c.encode("cycle_repeat", forKey: .type)
        case .playTracks(let tracks, let start, let source):
            try c.encode("play_tracks", forKey: .type)
            try c.encode(PlayTracks(tracks: tracks, start: start, source: source), forKey: .value)
        case .playRadio(let t):
            try c.encode("play_radio", forKey: .type)
            try c.encode(t, forKey: .value)
        case .enqueue(let t):
            try c.encode("enqueue", forKey: .type)
            try c.encode(t, forKey: .value)
        case .playNext(let t):
            try c.encode("play_next", forKey: .type)
            try c.encode(t, forKey: .value)
        case .jumpTo(let i):
            try c.encode("jump_to", forKey: .type)
            try c.encode(i, forKey: .value)
        case .removeFromQueue(let i):
            try c.encode("remove_from_queue", forKey: .type)
            try c.encode(i, forKey: .value)
        case .moveInQueue(let from, let to):
            try c.encode("move_in_queue", forKey: .type)
            try c.encode(Move(from: from, to: to), forKey: .value)
        case .clearQueue: try c.encode("clear_queue", forKey: .type)
        case .setLike(let l):
            try c.encode("set_like", forKey: .type)
            try c.encode(l, forKey: .value)
        case .toggleLike: try c.encode("toggle_like", forKey: .type)
        case .toggleDislike: try c.encode("toggle_dislike", forKey: .type)
        }
    }
}
