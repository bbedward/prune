import SwiftUI

/// The home feed's shelves, personal when signed in.
struct HomeView: View {
    @Environment(PruneStore.self) private var store

    var body: some View {
        LoadView(load: store.home) { feed in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 28) {
                    ForEach(Array(feed.shelves.enumerated()), id: \.offset) { _, shelf in
                        ShelfView(title: shelf.title, items: shelf.items)
                    }
                }
                .padding(.vertical)
            }
            .accessibilityIdentifier("home-feed")
        }
        .pageBackground()
        .navigationTitle("Home")
        .toolbar { SettingsButton() }
        .routes()
    }
}

/// Charts, new releases and moods.
struct ExploreView: View {
    @Environment(PruneStore.self) private var store

    var body: some View {
        LoadView(load: store.explore) { explore in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 28) {
                    if !explore.newAlbums.isEmpty {
                        ShelfView(title: "New albums and singles", items: explore.newAlbums.map(Item.album))
                    }
                    ForEach(Array(explore.charts.enumerated()), id: \.offset) { _, shelf in
                        ShelfView(title: shelf.title, items: shelf.items)
                    }
                    if !explore.newVideos.isEmpty {
                        ShelfView(title: "New music videos", items: explore.newVideos.map(Item.track))
                    }
                    if !explore.moods.isEmpty || !explore.genres.isEmpty {
                        MoodGrid(title: "Moods and genres", moods: explore.moods + explore.genres)
                    }
                }
                .padding(.vertical)
            }
        }
        .pageBackground()
        .navigationTitle("Explore")
        .toolbar { SettingsButton() }
        .routes()
    }
}

/// The moods and genres, as YouTube Music colours them.
private struct MoodGrid: View {
    let title: String
    let moods: [Mood]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.title3.bold()).padding(.horizontal)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 10)], spacing: 10) {
                ForEach(moods) { mood in
                    NavigationLink(value: Route.mood(id: mood.id, name: mood.name)) {
                        HStack(spacing: 0) {
                            Rectangle().fill(color(mood.color)).frame(width: 5)
                            Text(mood.name).font(.subheadline.weight(.medium)).lineLimit(1).padding(.horizontal, 10)
                            Spacer(minLength: 0)
                        }
                        .frame(height: 44)
                        .background(Theme.surface)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal)
        }
    }

    private func color(_ argb: UInt32) -> Color {
        Color(red: Double(argb >> 16 & 0xFF) / 255, green: Double(argb >> 8 & 0xFF) / 255, blue: Double(argb & 0xFF) / 255)
    }
}

/// A mood or genre: its shelves of playlists.
struct MoodView: View {
    @Environment(PruneStore.self) private var store
    let id: String
    let name: String

    var body: some View {
        LoadView(load: { try await store.mood(id) }) { shelves in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 28) {
                    ForEach(Array(shelves.enumerated()), id: \.offset) { _, shelf in
                        ShelfView(title: shelf.title, items: shelf.items)
                    }
                }
                .padding(.vertical)
            }
        }
        .pageBackground()
        .navigationTitle(name)
    }
}

/// Search, with YouTube Music's suggestions while typing.
struct SearchView: View {
    @Environment(PruneStore.self) private var store
    @State private var query = ""
    @State private var suggestions: [String] = []
    @State private var submitted: String?
    @State private var results: Loadable<SearchResults>?

    var body: some View {
        content
            .pageBackground()
            .navigationTitle("Search")
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Songs, albums, artists")
            .searchSuggestions {
                ForEach(suggestions, id: \.self) { suggestion in
                    Label(suggestion, systemImage: "magnifyingglass").searchCompletion(suggestion)
                }
            }
            .onSubmit(of: .search) { submitted = query }
            .task(id: query) {
                guard !query.trimmingCharacters(in: .whitespaces).isEmpty else {
                    suggestions = []
                    return
                }
                try? await Task.sleep(for: .milliseconds(200))
                guard !Task.isCancelled else { return }
                suggestions = (try? await store.suggestions(query)) ?? []
            }
            .task(id: submitted) {
                guard let submitted, !submitted.isEmpty else { return }
                results = .loading
                do {
                    results = .loaded(try await store.search(submitted))
                } catch is CancellationError {
                } catch {
                    results = .failed(error.localizedDescription)
                }
            }
            .toolbar { SettingsButton() }
            .routes()
    }

    @ViewBuilder
    private var content: some View {
        switch results {
        case nil:
            ContentUnavailableView("Search YouTube Music", systemImage: "magnifyingglass", description: Text("Find songs, albums, artists and playlists."))
        case .loading:
            ProgressView().controlSize(.large).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            ContentUnavailableView("Couldn't search", systemImage: "wifi.exclamationmark", description: Text(message))
        case .loaded(let r):
            SearchResultsView(results: r, query: submitted ?? query)
        }
    }
}

private struct SearchResultsView: View {
    @Environment(PruneStore.self) private var store
    let results: SearchResults
    let query: String

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 20) {
                if let corrected = results.correctedQuery {
                    Text("Showing results for \(Text(corrected).italic())")
                        .font(.footnote).foregroundStyle(Theme.secondary).padding(.horizontal)
                }
                if let top = results.top {
                    SectionTitle("Top result")
                    topResult(top)
                }
                if !results.tracks.isEmpty {
                    SectionTitle("Songs")
                    VStack(spacing: 14) {
                        ForEach(Array(results.tracks.enumerated()), id: \.offset) { index, track in
                            TrackRow(track: track) {
                                store.play(results.tracks, from: index, source: .search(query))
                            }
                        }
                    }
                    .padding(.horizontal)
                }
                if !results.albums.isEmpty { ShelfView(title: "Albums", items: results.albums.map(Item.album)) }
                if !results.artists.isEmpty { ShelfView(title: "Artists", items: results.artists.map(Item.artist)) }
                if !results.videos.isEmpty { ShelfView(title: "Videos", items: results.videos.map(Item.track)) }
                if !results.playlists.isEmpty { ShelfView(title: "Playlists", items: results.playlists.map(Item.playlist)) }
            }
            .padding(.vertical)
        }
        .scrollDismissesKeyboard(.immediately)
    }

    @ViewBuilder
    private func topResult(_ item: Item) -> some View {
        if case .track(let track) = item {
            TrackRow(track: track) { store.playRadio(track) }.padding(.horizontal)
        } else {
            ItemCard(item: item, width: 180).padding(.horizontal)
        }
    }
}

/// The signed-in account's playlists, albums, artists, liked songs and history.
struct LibraryView: View {
    @Environment(PruneStore.self) private var store
    @State private var section = LibrarySection.playlists

    enum LibrarySection: String, CaseIterable {
        case playlists = "Playlists"
        case albums = "Albums"
        case artists = "Artists"
        case liked = "Liked"
        case history = "History"
    }

    var body: some View {
        Group {
            if store.account == nil {
                ContentUnavailableView {
                    Label("Your library", systemImage: "music.note.house")
                } description: {
                    Text("Sign in to YouTube Music for your playlists, albums, liked songs and history.")
                } actions: {
                    Button("Sign In") { store.signInShown = true }.buttonStyle(.borderedProminent)
                }
            } else {
                LoadView(load: store.library) { library in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 16) {
                            Picker("Section", selection: $section) {
                                ForEach(LibrarySection.allCases, id: \.self) { Text($0.rawValue) }
                            }
                            .pickerStyle(.segmented)
                            .padding(.horizontal)
                            sectionContent(library)
                        }
                        .padding(.vertical)
                    }
                }
                .id("\(store.account?.name ?? "")-\(store.played)")
            }
        }
        .pageBackground()
        .navigationTitle("Library")
        .toolbar { SettingsButton() }
        .routes()
    }

    @ViewBuilder
    private func sectionContent(_ library: Library) -> some View {
        let columns = [GridItem(.adaptive(minimum: 150), spacing: 14, alignment: .top)]
        switch section {
        case .playlists:
            LazyVGrid(columns: columns, spacing: 18) {
                ForEach(library.playlists) { ItemCard(item: .playlist($0), width: 160) }
            }
            .padding(.horizontal)
        case .albums:
            LazyVGrid(columns: columns, spacing: 18) {
                ForEach(library.albums) { ItemCard(item: .album($0), width: 160) }
            }
            .padding(.horizontal)
        case .artists:
            LazyVGrid(columns: columns, spacing: 18) {
                ForEach(library.artists) { ItemCard(item: .artist($0), width: 160) }
            }
            .padding(.horizontal)
        case .liked:
            trackList(library.liked, source: .playlist("LM"))
        case .history:
            trackList(library.history, source: .none)
        }
    }

    private func trackList(_ tracks: [Track], source: QueueSource) -> some View {
        LazyVStack(spacing: 14) {
            ForEach(Array(tracks.enumerated()), id: \.offset) { index, track in
                TrackRow(track: track) { store.play(tracks, from: index, source: source) }
            }
        }
        .padding(.horizontal)
    }
}

/// Opens the settings, from every tab's bar.
struct SettingsButton: ToolbarContent {
    @Environment(PruneStore.self) private var store

    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarTrailing) {
            Button { store.settingsShown = true } label: {
                if let url = store.account?.avatarUrl.flatMap(URL.init(string:)) {
                    ArtworkView(url: url, circle: true).frame(width: 28, height: 28)
                } else {
                    Image(systemName: "gearshape")
                }
            }
            .accessibilityLabel("Settings")
        }
    }
}
