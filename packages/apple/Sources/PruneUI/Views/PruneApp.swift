import SwiftUI

/// The app: four tabs with the mini player above their bar, Now Playing as a sheet over them.
public struct PruneApp: App {
    @State private var store = PruneStore()
    @Environment(\.scenePhase) private var scenePhase

    public init() {}

    public var body: some Scene {
        WindowGroup {
            RootView()
                .environment(store)
                .preferredColorScheme(.dark)
                .tint(Theme.primary)
                .onAppear { store.start() }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background: store.foreground(false)
            case .active: store.foreground(true)
            default: break
            }
        }
    }
}

struct RootView: View {
    @Environment(PruneStore.self) private var store
    @State private var tab = Tab.home

    enum Tab: Hashable {
        case home, explore, search, library
    }

    var body: some View {
        @Bindable var store = store
        TabView(selection: $tab) {
            NavigationStack { HomeView() }
                .miniPlayer()
                .tabItem { Label("Home", systemImage: "house") }
                .tag(Tab.home)
            NavigationStack { ExploreView() }
                .miniPlayer()
                .tabItem { Label("Explore", systemImage: "safari") }
                .tag(Tab.explore)
            NavigationStack { SearchView() }
                .miniPlayer()
                .tabItem { Label("Search", systemImage: "magnifyingglass") }
                .tag(Tab.search)
            NavigationStack { LibraryView() }
                .miniPlayer()
                .tabItem { Label("Library", systemImage: "music.note.list") }
                .tag(Tab.library)
        }
        .overlay(alignment: .top) {
            if let toast = store.toast {
                Text(toast)
                    .font(.subheadline.weight(.medium))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.ultraThinMaterial, in: Capsule())
                    .overlay(Capsule().stroke(Theme.hairline))
                    .padding(.top, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
                    .accessibilityIdentifier("toast")
            }
        }
        .sheet(isPresented: $store.nowPlayingShown) {
            NowPlayingView().presentationBackground(Theme.background)
        }
        .sheet(isPresented: $store.settingsShown) { SettingsView() }
        .sheet(isPresented: $store.signInShown) { SignInView() }
        .animation(.snappy, value: store.track?.id)
    }
}

private extension View {
    /// The mini player, on top of the tab bar and out of the content's way.
    func miniPlayer() -> some View {
        safeAreaInset(edge: .bottom, spacing: 0) { MiniPlayer() }
            .toolbarBackground(Theme.background, for: .tabBar)
    }
}
