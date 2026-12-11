import Foundation
import SwiftUI
import UIKit

/// An answer with nothing in it.
struct Nothing: Decodable {
    init(from decoder: Decoder) throws {}
}

/// The app's state: what the core last said about the player, the lyrics of what is playing, the
/// account, and the commands the views send. Everything here is read and changed on the main
/// thread; the core's answers are awaited.
@Observable
final class PruneStore {
    /// Nil until the core first says how the player is.
    private(set) var state: PlayerState?
    private(set) var lyrics: LyricsState = .none
    private(set) var account: Account?
    /// The colour of what is playing (`Accent`), white until its cover is read.
    private(set) var accent: Color = Theme.accent
    private(set) var toast: String?
    /// Changes when a track plays to its end, so the library's history is fetched again.
    private(set) var played = 0
    var nowPlayingShown = false
    var signInShown = false
    var settingsShown = false
    private(set) var started = false

    @ObservationIgnored let bridge = CoreBridge()
    @ObservationIgnored private let nowPlaying = NowPlaying()
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    /// Lyrics that came before the state that starts their track.
    @ObservationIgnored private var earlyLyrics: (String, LyricsResult)?

    var track: Track? { state?.track }

    func start() {
        guard !started else { return }
        AudioSession.configure(onUnplug: { [weak self] in self?.send(.pause) })
        bridge.onEvent = { [weak self] event in self?.handle(event) }
        started = bridge.start(config: Self.config())
        guard started else {
            show("Prune's core couldn't start.")
            return
        }
        nowPlaying.attach(to: self)
        Task { @MainActor in await refreshAccount() }
    }

    private static func config() -> [String: Any] {
        let files = FileManager.default
        let support = files.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Prune")
        let caches = files.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("Prune")
        try? files.createDirectory(at: support, withIntermediateDirectories: true)
        try? files.createDirectory(at: caches, withIntermediateDirectories: true)
        var config: [String: Any] = [
            "data_dir": support.path,
            "cache_dir": caches.path,
            "platform": "ios",
            "app_version": Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "",
        ]
        // The roots for the core's HTTPS: rustls finds no system store on iOS.
        if let roots = Bundle.module.path(forResource: "cacert", ofType: "pem") {
            config["ca_file"] = roots
        }
        return config
    }

    // MARK: Events

    private func handle(_ event: CoreEvent) {
        switch event {
        case .state(let new):
            let changed = new.track?.id != state?.track?.id
            if let error = new.error, error != state?.error { show(error) }
            state = new
            if changed { trackChanged(new.track) }
            nowPlaying.update(new)
        case .seeked(let position):
            guard var current = state else { return }
            current.position = position
            current.sampledAtMs = Date().timeIntervalSince1970 * 1000
            state = current
            nowPlaying.update(current)
        case .lyrics(let videoId, let result):
            guard videoId == track?.id else {
                earlyLyrics = (videoId, result)
                return
            }
            lyrics = .loaded(videoId: videoId, result)
        case .toast(let message):
            show(message)
        case .trackEnded:
            played += 1
        }
    }

    private func trackChanged(_ track: Track?) {
        guard let track else {
            lyrics = .none
            withAnimation(.easeInOut(duration: 0.6)) { accent = Theme.accent }
            return
        }
        if let (id, result) = earlyLyrics, id == track.id {
            lyrics = .loaded(videoId: id, result)
        } else {
            lyrics = .loading
        }
        earlyLyrics = nil
        Task { @MainActor in
            guard let url = track.art(544), let image = await ArtworkLoader.shared.image(url), self.track?.id == track.id else { return }
            let color = await Task.detached(priority: .utility) { Accent.of(image) }.value
            withAnimation(.easeInOut(duration: 0.6)) { self.accent = color ?? Theme.accent }
        }
    }

    func show(_ message: String) {
        toastTask?.cancel()
        withAnimation(.snappy) { toast = message }
        toastTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(2.5))
            guard !Task.isCancelled else { return }
            withAnimation(.snappy) { self.toast = nil }
        }
    }

    // MARK: The player

    func send(_ command: PlayerCommand) {
        bridge.send(command)
    }

    /// Plays `tracks` from `index`, remembering where they came from for the radio after them.
    func play(_ tracks: [Track], from index: Int = 0, source: QueueSource = .none) {
        guard tracks.indices.contains(index) else { return }
        send(.playTracks(tracks, start: index, source: source))
    }

    /// Plays one track and fills the queue with its radio.
    func playRadio(_ track: Track) {
        send(.playRadio(track))
    }

    /// Seconds into the track now.
    func position(at date: Date = .now) -> Double {
        state?.position(at: date) ?? 0
    }

    func requestLyrics() {
        lyrics = track == nil ? .none : .loading
        bridge.send("lyrics")
    }

    // MARK: YouTube Music

    func home() async throws -> Feed { try await bridge.call("home") }
    func explore() async throws -> Explore { try await bridge.call("explore") }
    func search(_ query: String) async throws -> SearchResults { try await bridge.call("search", ["query": query]) }
    func suggestions(_ query: String) async throws -> [String] { try await bridge.call("suggestions", ["query": query]) }
    func album(_ id: String) async throws -> Album { try await bridge.call("album", ["id": id]) }
    func artist(_ id: String) async throws -> Artist { try await bridge.call("artist", ["id": id]) }
    func playlist(_ id: String) async throws -> Playlist { try await bridge.call("playlist", ["id": id]) }
    func library() async throws -> Library { try await bridge.call("library") }
    func mood(_ id: String) async throws -> [Shelf] { try await bridge.call("mood", ["id": id]) }

    // MARK: The account and settings

    @MainActor
    func refreshAccount() async {
        account = try? await bridge.call("account", as: Account?.self)
    }

    /// Signs in with the cookies the sign-in page collected. Throws when YouTube Music doesn't
    /// see them as signed in.
    @MainActor
    func signIn(cookieHeader: String) async throws {
        account = try await bridge.call("sign_in", ["cookie_header": cookieHeader], as: Account?.self)
        show(account.map { "Signed in as \($0.name)" } ?? "Signed in")
    }

    @MainActor
    func signOut() async {
        do {
            _ = try await bridge.call("sign_out", as: Nothing.self)
            account = nil
            show("Signed out")
        } catch {
            show(error.localizedDescription)
        }
    }

    /// The saved audio quality and equalizer preset.
    func savedSettings() async throws -> SavedSettings { try await bridge.call("settings") }

    func setQuality(_ quality: String) {
        bridge.send("set_quality", ["quality": quality])
    }

    func setEqualizer(_ preset: String) {
        bridge.send("set_equalizer", ["preset": preset])
    }

    /// The app went to the background (settings are saved then) or came back.
    func foreground(_ foreground: Bool) {
        guard started else { return }
        if !foreground { bridge.flush() }
        bridge.send("foreground", ["foreground": foreground])
    }
}
