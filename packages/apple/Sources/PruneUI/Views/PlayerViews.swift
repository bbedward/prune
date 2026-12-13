import AVKit
import SwiftUI

/// What is playing, above the tab bar. A tap or a swipe up opens Now Playing.
struct MiniPlayer: View {
    @Environment(PruneStore.self) private var store

    var body: some View {
        if let state = store.state, let track = state.track {
            HStack(spacing: 12) {
                ArtworkView(url: track.art(120), cornerRadius: 5).frame(width: 42, height: 42)
                VStack(alignment: .leading, spacing: 1) {
                    Text(track.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                    Text(track.artistLine).font(.caption).foregroundStyle(Theme.secondary).lineLimit(1)
                }
                Spacer(minLength: 0)
                if state.buffering {
                    ProgressView().frame(width: 36)
                } else {
                    Button { store.send(.playPause) } label: {
                        Image(systemName: state.isPlaying ? "pause.fill" : "play.fill").font(.title3).frame(width: 36, height: 36)
                    }
                    .accessibilityLabel(state.isPlaying ? "Pause" : "Play")
                }
                Button { store.send(.next) } label: {
                    Image(systemName: "forward.fill").font(.title3).frame(width: 36, height: 36)
                }
                .disabled(!state.canNext)
                .accessibilityLabel("Next")
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.primary)
            .padding(.horizontal, 10)
            .frame(height: Theme.miniPlayerHeight)
            .background {
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(.ultraThinMaterial)
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(Theme.surface.opacity(0.6)))
            }
            .overlay(alignment: .bottom) { MiniProgress().padding(.horizontal, 14) }
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
            .onTapGesture { store.nowPlayingShown = true }
            .gesture(DragGesture(minimumDistance: 10).onEnded { drag in
                guard drag.translation.height < -24 || drag.predictedEndTranslation.height < -80 else { return }
                store.nowPlayingShown = true
            })
            .padding(.horizontal, 8)
            .padding(.bottom, 4)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("mini-player")
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }
}

private struct MiniProgress: View {
    @Environment(PruneStore.self) private var store

    var body: some View {
        TimelineView(.animation(minimumInterval: 0.25, paused: store.state?.isPlaying != true)) { context in
            let duration = store.state?.duration ?? 0
            let fraction = duration > 0 ? store.position(at: context.date) / duration : 0
            GeometryReader { geometry in
                Capsule().fill(Theme.primary.opacity(0.8)).frame(width: geometry.size.width * fraction, height: 2)
            }
            .frame(height: 2)
        }
    }
}

/// The full player: art (or the lyrics, or the queue), the seek bar and the transport.
struct NowPlayingView: View {
    @Environment(PruneStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var page = Page.art

    enum Page {
        case art, lyrics, queue
    }

    var body: some View {
        ZStack {
            NowPlayingBackground(url: store.track?.art(544), accent: store.accent)
            if let state = store.state, let track = state.track {
                VStack(spacing: 18) {
                    Capsule().fill(Theme.tertiary).frame(width: 36, height: 5).padding(.top, 8)
                    switch page {
                    case .art:
                        Spacer(minLength: 0)
                        ArtworkView(url: track.art(1200), cornerRadius: 12)
                            .shadow(color: .black.opacity(0.55), radius: 30, y: 16)
                            .scaleEffect(state.isPlaying ? 1 : 0.9)
                            .animation(.spring(duration: 0.5, bounce: 0.25), value: state.isPlaying)
                            .padding(.horizontal, 8)
                        Spacer(minLength: 0)
                        TrackTitle(track: track, large: true)
                    case .lyrics:
                        CompactHeader(track: track)
                        LyricsView(accent: store.accent).frame(maxHeight: .infinity)
                    case .queue:
                        CompactHeader(track: track)
                        QueueView().frame(maxHeight: .infinity)
                    }
                    if let error = state.error {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .foregroundStyle(Theme.secondary)
                            .lineLimit(2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityIdentifier("player-error")
                    }
                    SeekBar(accent: store.accent)
                    Transport(state: state, accent: store.accent)
                    bottomBar
                }
                .padding(.horizontal, 24)
                .padding(.bottom, 8)
            } else {
                ContentUnavailableView("Nothing is playing", systemImage: "music.note")
            }
        }
        .foregroundStyle(Theme.primary)
        .accessibilityIdentifier("now-playing")
        .onChange(of: store.track == nil) { _, gone in if gone { dismiss() } }
    }

    private var bottomBar: some View {
        HStack {
            pageButton(.lyrics, symbol: "quote.bubble", label: "Lyrics")
            Spacer()
            RoutePicker(accent: store.accent).frame(width: 44, height: 44).accessibilityLabel("AirPlay")
            Spacer()
            pageButton(.queue, symbol: "list.bullet", label: "Queue")
        }
        .padding(.horizontal, 12)
    }

    private func pageButton(_ target: Page, symbol: String, label: String) -> some View {
        let on = page == target
        return Button {
            withAnimation(.spring(duration: 0.45, bounce: 0.15)) { page = on ? .art : target }
        } label: {
            Image(systemName: symbol)
                .symbolVariant(on ? .fill : .none)
                .font(.title3)
                .frame(width: 44, height: 44)
                .background(on ? Theme.primary.opacity(0.16) : .clear, in: Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The cover, blurred large behind everything and darkened, tinted with its accent.
private struct NowPlayingBackground: View {
    let url: URL?
    let accent: Color

    var body: some View {
        ZStack {
            Theme.background
            if let url {
                ArtworkView(url: url, cornerRadius: 0)
                    .scaleEffect(1.6)
                    .blur(radius: 70)
                    .opacity(0.55)
            }
            LinearGradient(colors: [accent.opacity(0.18), .clear, Theme.background.opacity(0.85)], startPoint: .top, endPoint: .bottom)
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
    }
}

/// The title and artists, with like and dislike.
private struct TrackTitle: View {
    @Environment(PruneStore.self) private var store
    let track: Track
    var large = false

    var body: some View {
        HStack(alignment: .center, spacing: 6) {
            VStack(alignment: .leading, spacing: 3) {
                Text(track.title).font(large ? .title2.bold() : .headline).lineLimit(1)
                Text(track.artistLine).font(large ? .title3 : .subheadline).foregroundStyle(Theme.secondary).lineLimit(1)
            }
            Spacer(minLength: 8)
            Button { store.send(.toggleDislike) } label: {
                Image(systemName: track.like == .dislike ? "hand.thumbsdown.fill" : "hand.thumbsdown").frame(width: 40, height: 40)
            }
            .accessibilityLabel("Dislike")
            Button { store.send(.toggleLike) } label: {
                Image(systemName: track.like == .like ? "hand.thumbsup.fill" : "hand.thumbsup").frame(width: 40, height: 40)
            }
            .accessibilityLabel("Like")
        }
        .font(.title3)
        .buttonStyle(.plain)
        .sensoryFeedback(.selection, trigger: track.like)
    }
}

/// The art and title, small, above the lyrics or the queue.
private struct CompactHeader: View {
    let track: Track

    var body: some View {
        HStack(spacing: 12) {
            ArtworkView(url: track.art(240), cornerRadius: 6).frame(width: 56, height: 56)
            TrackTitle(track: track)
        }
        .padding(.top, 4)
    }
}

/// Where playback is, moving on by itself between the core's samples. Drag to seek.
struct SeekBar: View {
    @Environment(PruneStore.self) private var store
    let accent: Color
    @State private var scrub: Double?

    var body: some View {
        let playing = store.state?.isPlaying == true
        TimelineView(.animation(minimumInterval: 1 / 30, paused: !playing || scrub != nil)) { context in
            let duration = max(store.state?.duration ?? store.track?.duration ?? 0, 0)
            let position = min(scrub ?? store.position(at: context.date), duration)
            VStack(spacing: 6) {
                GeometryReader { geometry in
                    let width = geometry.size.width
                    let fraction = duration > 0 ? position / duration : 0
                    ZStack(alignment: .leading) {
                        Capsule().fill(Theme.primary.opacity(0.2))
                        Capsule().fill(accent).frame(width: max(0, width * fraction))
                    }
                    .frame(height: scrub == nil ? 5 : 9)
                    .frame(maxHeight: .infinity)
                    .contentShape(Rectangle())
                    .gesture(
                        DragGesture(minimumDistance: 0)
                            .onChanged { value in
                                guard duration > 0 else { return }
                                scrub = min(max(value.location.x / width, 0), 1) * duration
                            }
                            .onEnded { _ in
                                guard let target = scrub else { return }
                                store.send(.seek(target))
                                Task { @MainActor in
                                    try? await Task.sleep(for: .milliseconds(500))
                                    scrub = nil
                                }
                            }
                    )
                    .animation(.snappy(duration: 0.2), value: scrub == nil)
                }
                .frame(height: 24)
                HStack {
                    Text(timeText(position))
                    Spacer()
                    Text("-" + timeText(max(0, duration - position)))
                }
                .font(.caption.monospacedDigit())
                .foregroundStyle(Theme.secondary)
            }
            .accessibilityElement()
            .accessibilityIdentifier("seek-bar")
            .accessibilityLabel("Position")
            .accessibilityValue("\(timeText(position)) of \(timeText(duration))")
            .accessibilityAdjustableAction { direction in
                store.send(.seekBy(direction == .increment ? 15 : -15))
            }
        }
    }
}

/// Shuffle, previous, play or pause, next, repeat.
private struct Transport: View {
    @Environment(PruneStore.self) private var store
    let state: PlayerState
    let accent: Color

    var body: some View {
        HStack {
            Button { store.send(.toggleShuffle) } label: {
                Image(systemName: "shuffle").foregroundStyle(state.shuffle ? accent : Theme.secondary).frame(width: 44, height: 44)
            }
            .accessibilityLabel("Shuffle")
            .accessibilityAddTraits(state.shuffle ? .isSelected : [])
            Spacer()
            Button { store.send(.previous) } label: {
                Image(systemName: "backward.fill").font(.title).frame(width: 56, height: 56)
            }
            .accessibilityLabel("Previous")
            Spacer()
            Button { store.send(.playPause) } label: {
                ZStack {
                    Circle().fill(Theme.primary)
                    if state.buffering {
                        ProgressView().tint(Theme.background)
                    } else {
                        Image(systemName: state.isPlaying ? "pause.fill" : "play.fill")
                            .font(.title.weight(.bold))
                            .foregroundStyle(Theme.background)
                            .contentTransition(.symbolEffect(.replace))
                    }
                }
                .frame(width: 72, height: 72)
            }
            .accessibilityLabel(state.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("play-pause")
            Spacer()
            Button { store.send(.next) } label: {
                Image(systemName: "forward.fill").font(.title).frame(width: 56, height: 56)
            }
            .disabled(!state.canNext)
            .accessibilityLabel("Next")
            Spacer()
            Button { store.send(.cycleRepeat) } label: {
                Image(systemName: state.repeat == .one ? "repeat.1" : "repeat")
                    .foregroundStyle(state.repeat == .none ? Theme.secondary : accent)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Repeat")
            .accessibilityValue(state.repeat.rawValue)
        }
        .font(.title3)
        .buttonStyle(.plain)
    }
}

/// AirPlay and Bluetooth: the system's route picker.
private struct RoutePicker: UIViewRepresentable {
    let accent: Color

    func makeUIView(context: Context) -> AVRoutePickerView {
        let picker = AVRoutePickerView()
        picker.prioritizesVideoDevices = false
        picker.tintColor = UIColor.white
        return picker
    }

    func updateUIView(_ picker: AVRoutePickerView, context: Context) {
        picker.activeTintColor = UIColor(accent)
    }
}

/// The queue: tap to play from a track, drag to reorder, swipe to remove.
struct QueueView: View {
    @Environment(PruneStore.self) private var store
    @State private var items: [Track] = []

    var body: some View {
        let current = store.state?.queueIndex
        ScrollViewReader { proxy in
            List {
                ForEach(Array(items.enumerated()), id: \.offset) { index, track in
                    Button { store.send(.jumpTo(index)) } label: {
                        HStack(spacing: 12) {
                            ArtworkView(url: track.art(120), cornerRadius: 4).frame(width: 44, height: 44)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(track.title).font(.subheadline.weight(index == current ? .bold : .regular)).lineLimit(1)
                                Text(track.artistLine).font(.caption).foregroundStyle(Theme.secondary).lineLimit(1)
                            }
                            Spacer(minLength: 0)
                            if index == current {
                                Image(systemName: "speaker.wave.2.fill").foregroundStyle(store.accent)
                            }
                        }
                        .opacity(current.map { index < $0 } == true ? 0.5 : 1)
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(index == current ? Theme.primary.opacity(0.08) : Color.clear)
                    .listRowSeparator(.hidden)
                    .id(index)
                }
                .onMove { from, to in
                    guard let source = from.first else { return }
                    let target = to > source ? to - 1 : to
                    items.move(fromOffsets: from, toOffset: to)
                    store.send(.moveInQueue(from: source, to: target))
                }
                .onDelete { offsets in
                    guard let index = offsets.first else { return }
                    items.remove(atOffsets: offsets)
                    store.send(.removeFromQueue(index))
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .overlay {
                if items.isEmpty { ContentUnavailableView("The queue is empty", systemImage: "list.bullet") }
            }
            .onAppear {
                items = store.state?.queue ?? []
                if let current { proxy.scrollTo(current, anchor: .top) }
            }
            .onChange(of: store.state?.queue) { _, queue in items = queue ?? [] }
        }
        .accessibilityIdentifier("queue")
    }
}
