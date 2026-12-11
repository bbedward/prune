import SwiftUI

/// Where a tab's stack can go.
enum Route: Hashable {
    case album(String)
    case artist(String)
    case playlist(String)
    case mood(id: String, name: String)
}

/// What a page fetches: shown as soon as it is there, an error with a retry when it fails.
enum Loadable<Value> {
    case loading
    case loaded(Value)
    case failed(String)
}

/// A page whose content comes from the core.
/// Loaded again when the account changes, so signing in or out never leaves the other account's page.
struct LoadView<Value, Content: View>: View {
    @Environment(PruneStore.self) private var store
    let load: () async throws -> Value
    @ViewBuilder let content: (Value) -> Content
    @State private var value: Loadable<Value> = .loading
    @State private var attempt = 0

    var body: some View {
        Group {
            switch value {
            case .loading:
                ProgressView().controlSize(.large).frame(maxWidth: .infinity, maxHeight: .infinity)
            case .loaded(let v):
                content(v)
            case .failed(let message):
                ContentUnavailableView {
                    Label("Couldn't load", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(message)
                } actions: {
                    Button("Try Again") { attempt += 1 }.buttonStyle(.bordered)
                }
            }
        }
        .task(id: "\(attempt)|\(store.account?.handle ?? store.account?.name ?? "")") { await fetch() }
        .refreshable { await fetch() }
    }

    private func fetch() async {
        do {
            value = .loaded(try await load())
        } catch is CancellationError {
        } catch {
            if case .loaded = value { return }
            value = .failed(error.localizedDescription)
        }
    }
}

/// A track in a list: its art (or its number on an album), title, artists, and a menu.
struct TrackRow: View {
    @Environment(PruneStore.self) private var store
    let track: Track
    var number: Int?
    let play: () -> Void

    var body: some View {
        let current = store.track?.id == track.id
        Button(action: play) {
            HStack(spacing: 12) {
                if let number {
                    Text("\(number)")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(current ? store.accent : Theme.tertiary)
                        .frame(width: 28)
                } else {
                    ArtworkView(url: track.art(120)).frame(width: Theme.rowArt, height: Theme.rowArt)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(track.title)
                        .font(.body.weight(current ? .semibold : .regular))
                        .foregroundStyle(current ? store.accent : Theme.primary)
                        .lineLimit(1)
                    HStack(spacing: 4) {
                        if track.explicit {
                            Image(systemName: "e.square.fill").font(.caption2).foregroundStyle(Theme.tertiary)
                        }
                        Text(track.subtitle).font(.subheadline).foregroundStyle(Theme.secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
                if current, store.state?.isPlaying == true {
                    Image(systemName: "waveform").symbolEffect(.variableColor.iterative).foregroundStyle(store.accent)
                }
                if let duration = track.duration {
                    Text(timeText(duration)).font(.footnote.monospacedDigit()).foregroundStyle(Theme.tertiary)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("track-row")
        .contextMenu { TrackMenu(track: track) }
    }
}

/// What can be done with a track besides playing it.
struct TrackMenu: View {
    @Environment(PruneStore.self) private var store
    let track: Track

    var body: some View {
        Button { store.send(.playNext([track])); store.show("Plays next") } label: {
            Label("Play Next", systemImage: "text.line.first.and.arrowtriangle.forward")
        }
        Button { store.send(.enqueue([track])); store.show("Added to the queue") } label: {
            Label("Add to Queue", systemImage: "text.append")
        }
        Button { store.playRadio(track) } label: {
            Label("Start Radio", systemImage: "dot.radiowaves.left.and.right")
        }
        if let album = track.album {
            NavigationLink(value: Route.album(album.id)) { Label("Go to Album", systemImage: "square.stack") }
        }
        if let artist = track.artists.first(where: { $0.id != nil }), let id = artist.id {
            NavigationLink(value: Route.artist(id)) { Label("Go to Artist", systemImage: "music.mic") }
        }
    }
}

/// A shelf's card: art above, title and subtitle below. Tracks play, the rest open.
struct ItemCard: View {
    @Environment(PruneStore.self) private var store
    let item: Item
    var width: CGFloat = Theme.cardArt

    var body: some View {
        switch item {
        case .track(let track):
            Button { store.playRadio(track) } label: { face }
                .buttonStyle(.plain)
                .contextMenu { TrackMenu(track: track) }
                .accessibilityIdentifier("track-card")
        case .album(let album):
            NavigationLink(value: Route.album(album.id)) { face }.buttonStyle(.plain)
        case .artist(let artist):
            NavigationLink(value: Route.artist(artist.id)) { face }.buttonStyle(.plain)
        case .playlist(let playlist):
            NavigationLink(value: Route.playlist(playlist.id)) { face }.buttonStyle(.plain)
        }
    }

    private var isArtist: Bool {
        if case .artist = item { return true }
        return false
    }

    private var face: some View {
        VStack(alignment: isArtist ? .center : .leading, spacing: 6) {
            ArtworkView(url: item.thumbnails.url(size: 360), circle: isArtist)
                .frame(width: width, height: width)
            Text(item.title).font(.subheadline.weight(.medium)).foregroundStyle(Theme.primary).lineLimit(1)
            Text(item.subtitle).font(.caption).foregroundStyle(Theme.secondary).lineLimit(1)
        }
        .frame(width: width, alignment: isArtist ? .center : .leading)
        .multilineTextAlignment(isArtist ? .center : .leading)
        .contentShape(Rectangle())
    }
}

/// A titled row of cards that scrolls sideways.
struct ShelfView: View {
    let title: String
    let items: [Item]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.title3.bold()).foregroundStyle(Theme.primary).padding(.horizontal)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 14) {
                    ForEach(items) { ItemCard(item: $0) }
                }
                .padding(.horizontal)
            }
        }
    }
}

/// A section title in a list page.
struct SectionTitle: View {
    let title: String

    init(_ title: String) { self.title = title }

    var body: some View {
        Text(title)
            .font(.title3.bold())
            .foregroundStyle(Theme.primary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal)
            .padding(.top, 8)
    }
}

extension View {
    /// The pages a tab's stack can show.
    func routes() -> some View {
        navigationDestination(for: Route.self) { route in
            switch route {
            case .album(let id): AlbumView(id: id)
            case .artist(let id): ArtistView(id: id)
            case .playlist(let id): PlaylistView(id: id)
            case .mood(let id, let name): MoodView(id: id, name: name)
            }
        }
    }
}
