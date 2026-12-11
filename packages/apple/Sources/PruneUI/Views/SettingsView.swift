import SwiftUI
import WebKit

/// The account, the sound and Prune itself.
struct SettingsView: View {
    @Environment(PruneStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    /// What the core has saved, once it said.
    @State private var saved: SavedSettings?
    @State private var signingOut = false
    @State private var signingIn = false

    static let qualities = [("best", "Best"), ("high", "High"), ("low", "Low")]
    static let presets = [
        ("flat", "Off"), ("bass", "Bass Boost"), ("treble", "Treble"), ("vocal", "Vocal"), ("rock", "Rock"),
        ("pop", "Pop"), ("electronic", "Electronic"), ("jazz", "Jazz"), ("classical", "Classical"),
    ]

    var body: some View {
        NavigationStack {
            Form {
                Section("YouTube Music") {
                    if let account = store.account {
                        HStack(spacing: 12) {
                            ArtworkView(url: account.avatarUrl.flatMap(URL.init(string:)), circle: true).frame(width: 44, height: 44)
                            VStack(alignment: .leading) {
                                Text(account.name).font(.headline)
                                if let handle = account.handle { Text(handle).font(.subheadline).foregroundStyle(Theme.secondary) }
                            }
                        }
                        Button("Sign Out", role: .destructive) { signingOut = true }
                    } else {
                        Button("Sign In") { signingIn = true }
                        Text("Signed in, Home is yours and the library, likes and history come along.")
                            .font(.footnote).foregroundStyle(Theme.secondary)
                    }
                }
                Section {
                    Picker("Audio Quality", selection: setting(\.quality, store.setQuality)) {
                        ForEach(Self.qualities, id: \.0) { Text($0.1).tag($0.0) }
                    }
                    .disabled(saved == nil)
                    Picker("Equalizer", selection: setting(\.equalizer, store.setEqualizer)) {
                        ForEach(Self.presets, id: \.0) { Text($0.1).tag($0.0) }
                    }
                    .disabled(saved == nil)
                } header: {
                    Text("Sound")
                } footer: {
                    Text("Lower quality uses less data.")
                }
                Section {
                    NavigationLink("About Prune") { AboutView() }
                    LabeledContent("Version", value: AboutView.version)
                }
            }
            .scrollContentBackground(.hidden)
            .pageBackground()
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .task { saved = try? await store.savedSettings() }
            .sheet(isPresented: $signingIn) { SignInView() }
            .confirmationDialog("Sign out of YouTube Music?", isPresented: $signingOut, titleVisibility: .visible) {
                Button("Sign Out", role: .destructive) { Task { await store.signOut() } }
            }
        }
    }
}

extension SettingsView {
    /// One saved setting, sent to the core when it changes.
    private func setting(_ key: WritableKeyPath<SavedSettings, String>, _ send: @escaping (String) -> Void) -> Binding<String> {
        Binding(
            get: { saved?[keyPath: key] ?? "" },
            set: { value in
                saved?[keyPath: key] = value
                send(value)
            }
        )
    }
}

struct AboutView: View {
    static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(short) (\(build))"
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                Image("Plum", bundle: .main)
                    .resizable()
                    .scaledToFit()
                    .frame(width: 96, height: 96)
                    .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                Text("Prune").font(.largeTitle.bold())
                Text(Self.version).font(.subheadline).foregroundStyle(Theme.secondary)
                Text("YouTube Music as a real app. A native player, with nothing of a browser in it, rewritten from Pear Desktop.")
                    .multilineTextAlignment(.center)
                    .foregroundStyle(Theme.secondary)
                VStack(spacing: 10) {
                    Link("prune.eat", destination: URL(string: "https://prune.eat")!)
                    Link("Source code", destination: URL(string: "https://github.com/bbedward/prune")!)
                    Link("Privacy", destination: URL(string: "https://prune.eat/privacy")!)
                }
                .padding(.top, 8)
                Text("MIT licensed. Prune is unofficial: Google and YouTube don't make it or endorse it. It sends no telemetry.")
                    .font(.footnote)
                    .multilineTextAlignment(.center)
                    .foregroundStyle(Theme.tertiary)
                    .padding(.top, 12)
            }
            .padding(24)
        }
        .pageBackground()
        .navigationTitle("About")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Google's sign-in page. Once it lands on music.youtube.com, the cookies YouTube set make the
/// Cookie header the core signs in with; then everything the page stored is wiped.
struct SignInView: View {
    @Environment(PruneStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var working = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            SignInPage { header in
                guard !working else { return }
                working = true
                Task { @MainActor in
                    do {
                        try await store.signIn(cookieHeader: header)
                        dismiss()
                    } catch {
                        self.error = error.localizedDescription
                        working = false
                    }
                }
            }
            .ignoresSafeArea(edges: .bottom)
            .overlay {
                if working { ProgressView().controlSize(.large).padding(24).background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16)) }
            }
            .navigationTitle("Sign In")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
            .alert("Couldn't sign in", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
                Button("OK") { dismiss() }
            } message: {
                Text(error ?? "")
            }
        }
        .onDisappear { SignInPage.wipe() }
    }
}

private struct SignInPage: UIViewRepresentable {
    static let start = URL(string: "https://accounts.google.com/ServiceLogin?continue=https://music.youtube.com")!
    /// Google turns away pages that don't say they are a browser.
    static let userAgent = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1"

    let signedIn: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(signedIn: signedIn) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.customUserAgent = Self.userAgent
        view.navigationDelegate = context.coordinator
        view.isOpaque = false
        view.backgroundColor = .black
        view.load(URLRequest(url: Self.start))
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {}

    /// Forgets every cookie and everything else web pages stored.
    static func wipe() {
        let store = WKWebsiteDataStore.default()
        store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast) {}
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        let signedIn: (String) -> Void
        private var done = false

        init(signedIn: @escaping (String) -> Void) {
            self.signedIn = signedIn
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard !done, webView.url?.host == "music.youtube.com" else { return }
            let cookies = webView.configuration.websiteDataStore.httpCookieStore
            cookies.getAllCookies { [weak self] all in
                guard let self, !self.done else { return }
                let youtube = all.filter { $0.domain.hasSuffix("youtube.com") }
                guard youtube.contains(where: { $0.name == "SAPISID" || $0.name == "__Secure-3PAPISID" }) else { return }
                self.done = true
                let header = youtube.map { "\($0.name)=\($0.value)" }.joined(separator: "; ")
                webView.configuration.websiteDataStore.removeData(
                    ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast
                ) {}
                self.signedIn(header)
            }
        }
    }
}
