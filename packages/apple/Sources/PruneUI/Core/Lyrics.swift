import Foundation

// prune-lyrics' result as the `lyrics` event carries it (crates/prune-lyrics/src/types.rs): the
// lyrics' fields inline, times in seconds, lines and words with one-letter keys.

struct LyricWord: Codable, Hashable {
    var start: Double
    /// 0 when unknown.
    var end: Double
    var text: String

    enum CodingKeys: String, CodingKey {
        case start = "t"
        case end = "e"
        case text = "x"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        start = try c.decode(Double.self, forKey: .start)
        end = try c.decodeIfPresent(Double.self, forKey: .end) ?? 0
        text = try c.decode(String.self, forKey: .text)
    }
}

struct LyricLine: Codable, Hashable {
    var start: Double
    /// 0 when unknown.
    var end: Double
    var text: String
    /// Only for word-synced sources.
    var words: [LyricWord]
    /// A key into `LyricsResult.voices`, or empty.
    var voice: String
    /// A backing vocal.
    var background: Bool
    /// Shared by a lead line and its backing vocal; 0 when not grouped.
    var group: Int

    enum CodingKeys: String, CodingKey {
        case start = "t"
        case end = "e"
        case text = "x"
        case words = "w"
        case voice, background, group
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        start = try c.decode(Double.self, forKey: .start)
        end = try c.decodeIfPresent(Double.self, forKey: .end) ?? 0
        text = try c.decode(String.self, forKey: .text)
        words = try c.decodeIfPresent([LyricWord].self, forKey: .words) ?? []
        voice = try c.decodeIfPresent(String.self, forKey: .voice) ?? ""
        background = try c.decodeIfPresent(Bool.self, forKey: .background) ?? false
        group = try c.decodeIfPresent(Int.self, forKey: .group) ?? 0
    }
}

struct LyricVoice: Codable, Hashable {
    var name: String
    /// "person" or "group".
    var kind: String?

    enum CodingKeys: String, CodingKey {
        case name
        case kind = "type"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        kind = try c.decodeIfPresent(String.self, forKey: .kind)
    }
}

struct LyricsAttribution: Codable, Hashable {
    var name: String
    var url: String
    var contributor: String

    enum CodingKeys: String, CodingKey {
        case name, url, contributor
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        url = try c.decodeIfPresent(String.self, forKey: .url) ?? ""
        contributor = try c.decodeIfPresent(String.self, forKey: .contributor) ?? ""
    }
}

struct LyricsResult: Codable, Hashable {
    var found: Bool
    /// The provider, such as "lrclib".
    var source: String
    var attribution: LyricsAttribution?
    /// Sorted by start; empty when the source has no timing.
    var synced: [LyricLine]
    var plain: String
    var instrumental: Bool
    var voices: [String: LyricVoice]
    /// Set when the lookup failed.
    var error: String?

    enum CodingKeys: String, CodingKey {
        case found, source, attribution, synced, plain, instrumental, voices, error
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        found = try c.decodeIfPresent(Bool.self, forKey: .found) ?? false
        source = try c.decodeIfPresent(String.self, forKey: .source) ?? ""
        attribution = try c.decodeIfPresent(LyricsAttribution.self, forKey: .attribution)
        synced = try c.decodeIfPresent([LyricLine].self, forKey: .synced) ?? []
        plain = try c.decodeIfPresent(String.self, forKey: .plain) ?? ""
        instrumental = try c.decodeIfPresent(Bool.self, forKey: .instrumental) ?? false
        voices = try c.decodeIfPresent([String: LyricVoice].self, forKey: .voices) ?? [:]
        error = try c.decodeIfPresent(String.self, forKey: .error)
    }

    var isWordSynced: Bool { synced.contains { !$0.words.isEmpty } }

    /// The voices in the order they first sing: the first takes the leading side, the next the
    /// trailing one, and so on.
    var voiceOrder: [String] {
        var order: [String] = []
        for line in synced where !line.voice.isEmpty && !order.contains(line.voice) {
            order.append(line.voice)
        }
        return order
    }
}

/// The lyrics of what is playing, as the Now Playing sheet shows them.
enum LyricsState: Equatable {
    case none
    case loading
    case loaded(videoId: String, LyricsResult)
}
