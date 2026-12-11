import AVFoundation
import MediaPlayer
import UIKit

/// The lock screen, Control Center and the headphones' buttons: what is playing, where in it and
/// how fast (so iOS moves the time on by itself, exactly as the core does), and the commands back.
final class NowPlaying {
    private weak var store: PruneStore?
    /// The track whose artwork is set or being fetched: each cover is downloaded once.
    private var artworkFor: String?
    private var artwork: MPMediaItemArtwork?

    func attach(to store: PruneStore) {
        self.store = store
        let center = MPRemoteCommandCenter.shared()
        func on(_ command: MPRemoteCommand, _ action: @escaping (MPRemoteCommandEvent) -> MPRemoteCommandHandlerStatus) {
            command.isEnabled = true
            command.addTarget(handler: action)
        }
        on(center.playCommand) { [weak store] _ in store?.send(.play); return .success }
        on(center.pauseCommand) { [weak store] _ in store?.send(.pause); return .success }
        on(center.togglePlayPauseCommand) { [weak store] _ in store?.send(.playPause); return .success }
        on(center.nextTrackCommand) { [weak store] _ in store?.send(.next); return .success }
        on(center.previousTrackCommand) { [weak store] _ in store?.send(.previous); return .success }
        on(center.changePlaybackPositionCommand) { [weak store] event in
            guard let event = event as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
            store?.send(.seek(event.positionTime))
            return .success
        }
        on(center.likeCommand) { [weak store] _ in store?.send(.toggleLike); return .success }
        on(center.dislikeCommand) { [weak store] _ in store?.send(.toggleDislike); return .success }
        center.likeCommand.localizedTitle = "Like"
        center.likeCommand.localizedShortTitle = "Like"
        center.dislikeCommand.localizedTitle = "Dislike"
        center.dislikeCommand.localizedShortTitle = "Dislike"
        center.stopCommand.isEnabled = false
        center.seekForwardCommand.isEnabled = false
        center.seekBackwardCommand.isEnabled = false
        center.skipForwardCommand.isEnabled = false
        center.skipBackwardCommand.isEnabled = false
    }

    func update(_ state: PlayerState) {
        let info = MPNowPlayingInfoCenter.default()
        let commands = MPRemoteCommandCenter.shared()
        guard let track = state.track else {
            info.nowPlayingInfo = nil
            artworkFor = nil
            artwork = nil
            return
        }
        commands.nextTrackCommand.isEnabled = state.canNext
        commands.previousTrackCommand.isEnabled = true
        commands.likeCommand.isActive = track.like == .like
        commands.dislikeCommand.isActive = track.like == .dislike

        var now: [String: Any] = [
            MPMediaItemPropertyTitle: track.title,
            MPMediaItemPropertyArtist: track.artistLine,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
            // Sampled now, so the elapsed time and the rate together say where playback is.
            MPNowPlayingInfoPropertyElapsedPlaybackTime: state.position(at: .now),
            MPNowPlayingInfoPropertyPlaybackRate: state.rate,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
            MPNowPlayingInfoPropertyExternalContentIdentifier: track.id,
        ]
        if let album = track.album?.name { now[MPMediaItemPropertyAlbumTitle] = album }
        if let duration = state.duration ?? track.duration { now[MPMediaItemPropertyPlaybackDuration] = duration }
        if let index = state.queueIndex {
            now[MPNowPlayingInfoPropertyPlaybackQueueIndex] = index
            now[MPNowPlayingInfoPropertyPlaybackQueueCount] = state.queue.count
        }
        if artworkFor == track.id, let artwork {
            now[MPMediaItemPropertyArtwork] = artwork
        }
        info.nowPlayingInfo = now
        fetchArtwork(track, url: state.artUrl.flatMap(URL.init(string:)) ?? track.art(544))
    }

    private func fetchArtwork(_ track: Track, url: URL?) {
        guard artworkFor != track.id else { return }
        artworkFor = track.id
        artwork = nil
        guard let url else { return }
        Task { @MainActor [weak self] in
            guard let image = await ArtworkLoader.shared.image(url), let self, self.artworkFor == track.id else { return }
            let artwork = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
            self.artwork = artwork
            var now = MPNowPlayingInfoCenter.default().nowPlayingInfo ?? [:]
            guard now[MPNowPlayingInfoPropertyExternalContentIdentifier] as? String == track.id else { return }
            now[MPMediaItemPropertyArtwork] = artwork
            MPNowPlayingInfoCenter.default().nowPlayingInfo = now
        }
    }
}

/// The audio session: playback that goes on in the background and past the silent switch. The
/// core's engine pauses for interruptions (a call, Siri) and resumes when iOS says to; here the
/// session is made active again after one, and playback pauses when headphones are unplugged.
enum AudioSession {
    private static var observers: [NSObjectProtocol] = []

    static func configure(onUnplug: @escaping () -> Void) {
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, policy: .longFormAudio)
            try session.setActive(true)
        } catch {
            print("prune: the audio session: \(error)")
        }
        let center = NotificationCenter.default
        observers = [
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: session, queue: .main) { note in
                guard let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                      AVAudioSession.InterruptionType(rawValue: raw) == .ended else { return }
                try? session.setActive(true)
            },
            center.addObserver(forName: AVAudioSession.routeChangeNotification, object: session, queue: .main) { note in
                guard let raw = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                      AVAudioSession.RouteChangeReason(rawValue: raw) == .oldDeviceUnavailable else { return }
                onUnplug()
            },
            center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: session, queue: .main) { _ in
                try? session.setCategory(.playback, mode: .default, policy: .longFormAudio)
                try? session.setActive(true)
            },
        ]
    }
}
