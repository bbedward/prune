import SwiftUI

/// Prune's look, the desktop's: dark first, a near-black and near-white tinted towards plum
/// (oklch(0.16 0.006 300) and oklch(0.96 0.004 300)), and the plum accent oklch(0.68 0.16 318).
/// While a song plays the accent takes its cover's colour (`PruneStore.accent`), as the desktop's
/// "Album colour theme" does.
enum Theme {
    /// #0e0d0f.
    static let background = Color(red: 14 / 255, green: 13 / 255, blue: 15 / 255)
    static let surface = Color(red: 24 / 255, green: 22 / 255, blue: 26 / 255)
    static let placeholder = Color(red: 34 / 255, green: 33 / 255, blue: 37 / 255)
    /// #f2f1f4.
    static let primary = Color(red: 242 / 255, green: 241 / 255, blue: 244 / 255)
    /// Prune's plum, #c075d7: the accent when nothing is playing or the cover has no colour.
    static let accent = Color(red: 192 / 255, green: 117 / 255, blue: 215 / 255)
    static let secondary = Color.white.opacity(0.62)
    static let tertiary = Color.white.opacity(0.38)
    static let hairline = Color.white.opacity(0.08)

    static let artRadius: CGFloat = 6
    static let cardArt: CGFloat = 148
    static let rowArt: CGFloat = 48
    static let miniPlayerHeight: CGFloat = 60
}

extension View {
    /// The page behind a screen.
    func pageBackground() -> some View {
        background(Theme.background.ignoresSafeArea())
    }
}

/// Seconds as m:ss (or h:mm:ss).
func timeText(_ seconds: Double) -> String {
    guard seconds.isFinite, seconds >= 0 else { return "0:00" }
    let total = Int(seconds)
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60)
    return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
}

/// A wide pill: the accent with dark words for the page's main action, a dark one beside it.
struct PillButtonStyle: ButtonStyle {
    var prominent = false

    func makeBody(configuration: Configuration) -> some View {
        Pill(configuration: configuration, prominent: prominent)
    }

    private struct Pill: View {
        @Environment(PruneStore.self) private var store
        let configuration: ButtonStyleConfiguration
        let prominent: Bool

        var body: some View {
            configuration.label
                .font(.body.weight(.semibold))
                .foregroundStyle(prominent ? Theme.background : Theme.primary)
                .frame(maxWidth: .infinity, minHeight: 46)
                .background(prominent ? store.accent : Theme.surface, in: Capsule())
                .opacity(configuration.isPressed ? 0.7 : 1)
        }
    }
}
