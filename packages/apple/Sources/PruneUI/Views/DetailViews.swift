import SwiftUI

/// The top of an album or playlist: its art, name, who made it, and play and shuffle.
private struct CollectionHeader: View {
    let art: URL?
    let title: String
    let subtitle: String
    let description: String?
    let play: () -> Void
    let shuffle: () -> Void

    var body: some View {
        VStack(spacing: 14) {
            ArtworkView(url: art, cornerRadius: 10)
                .frame(width: 240, height: 240)
                .shadow(color: .black.opacity(0.5), radius: 24, y: 12)
            VStack(spacing: 4) {
                Text(title).font(.title2.bold()).multilineTextAlignment(.center)
                Text(subtitle).font(.subheadline).foregroundStyle(Theme.secondary).multilineTextAlignment(.center)
            }
            HStack(spacing: 12) {
                Button(action: play) { Label("Play", systemImage: "play.fill") }
                    .buttonStyle(PillButtonStyle(prominent: true))
                Button(action: shuffle) { Label("Shuffle", systemImage: "shuffle") }
                    .buttonStyle(PillButtonStyle())
            }
            if let description, !description.isEmpty {
                Text(description).font(.footnote).foregroundStyle(Theme.secondary).lineLimit(3)
            }
        }
        .padding(.horizontal)
    }
}

/// Plays a list shuffled: shuffle on, then from a random track.
private func playShuffled(_ store: PruneStore, _ tracks: [Track], source: QueueSource) {
    guard !tracks.isEmpty else { return }
    store.send(.setShuffle(true))
    store.play(tracks, from: Int.random(in: tracks.indices), source: source)
}

struct AlbumView: View {
    @Environment(PruneStore.self) private var store
    let id: String

    var body: some View {
        LoadView(load: { try await store.album(id) }) { album in
            ScrollView {
                VStack(spacing: 20) {
                    CollectionHeader(
                        art: album.summary.thumbnails.url(size: 720),
                        title: album.summary.name,
                        subtitle: album.summary.subtitle,
                        description: album.description,
                        play: {
                            store.send(.setShuffle(false))
                            store.play(album.tracks, source: .album(id))
                        },
                        shuffle: { playShuffled(store, album.tracks, source: .album(id)) }
                    )
                    LazyVStack(spacing: 18) {
                        ForEach(Array(album.tracks.enumerated()), id: \.offset) { index, track in
                            TrackRow(track: track, number: index + 1) { store.play(album.tracks, from: index, source: .album(id)) }
                        }
                    }
                    .padding(.horizontal)
                }
                .padding(.vertical)
            }
        }
        .pageBackground()
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct PlaylistView: View {
    @Environment(PruneStore.self) private var store
    let id: String

    var body: some View {
        LoadView(load: { try await store.playlist(id) }) { playlist in
            ScrollView {
                VStack(spacing: 20) {
                    CollectionHeader(
                        art: playlist.summary.thumbnails.url(size: 720),
                        title: playlist.summary.name,
                        subtitle: playlist.summary.subtitle,
                        description: playlist.description,
                        play: {
                            store.send(.setShuffle(false))
                            store.play(playlist.tracks, source: .playlist(id))
                        },
                        shuffle: { playShuffled(store, playlist.tracks, source: .playlist(id)) }
                    )
                    LazyVStack(spacing: 14) {
                        ForEach(Array(playlist.tracks.enumerated()), id: \.offset) { index, track in
                            TrackRow(track: track) { store.play(playlist.tracks, from: index, source: .playlist(id)) }
                        }
                    }
                    .padding(.horizontal)
                }
                .padding(.vertical)
            }
        }
        .pageBackground()
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct ArtistView: View {
    @Environment(PruneStore.self) private var store
    let id: String

    var body: some View {
        LoadView(load: { try await store.artist(id) }) { artist in
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    header(artist)
                    if !artist.topTracks.isEmpty {
                        SectionTitle("Songs")
                        LazyVStack(spacing: 14) {
                            ForEach(Array(artist.topTracks.prefix(10).enumerated()), id: \.offset) { index, track in
                                TrackRow(track: track) { store.play(artist.topTracks, from: index, source: .artist(id)) }
                            }
                        }
                        .padding(.horizontal)
                    }
                    if !artist.albums.isEmpty { ShelfView(title: "Albums", items: artist.albums.map(Item.album)) }
                    if !artist.singles.isEmpty { ShelfView(title: "Singles", items: artist.singles.map(Item.album)) }
                    if !artist.related.isEmpty { ShelfView(title: "Fans also like", items: artist.related.map(Item.artist)) }
                    if let description = artist.description, !description.isEmpty {
                        SectionTitle("About")
                        Text(description).font(.subheadline).foregroundStyle(Theme.secondary).padding(.horizontal)
                    }
                }
                .padding(.bottom)
            }
        }
        .pageBackground()
        .navigationBarTitleDisplayMode(.inline)
    }

    private func header(_ artist: Artist) -> some View {
        VStack(spacing: 12) {
            ArtworkView(url: artist.summary.thumbnails.url(size: 600), circle: true)
                .frame(width: 200, height: 200)
            Text(artist.summary.name).font(.largeTitle.bold()).multilineTextAlignment(.center)
            if let subscribers = artist.summary.subscribers {
                Text("\(subscribers) subscribers").font(.subheadline).foregroundStyle(Theme.secondary)
            }
            HStack(spacing: 12) {
                Button { playShuffled(store, artist.topTracks, source: .artist(id)) } label: {
                    Label("Shuffle", systemImage: "shuffle")
                }
                .buttonStyle(PillButtonStyle(prominent: true))
                Button {
                    guard let first = artist.topTracks.first else { return }
                    store.playRadio(first)
                } label: {
                    Label("Radio", systemImage: "dot.radiowaves.left.and.right")
                }
                .buttonStyle(PillButtonStyle())
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal)
        .padding(.top)
    }
}
