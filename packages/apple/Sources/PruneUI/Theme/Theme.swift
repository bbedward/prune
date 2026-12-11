import SwiftUI

/// Prune's look: monochrome, dark first. White on the near-black of the icon; colour only comes
/// from the music (the cover's accent in Now Playing and the lyrics).
enum Theme {
    /// #0a0b0f, the icon's background.
    static let background = Color(red: 10 / 255, green: 11 / 255, blue: 15 / 255)
    static let surface = Color(red: 22 / 255, green: 23 / 255, blue: 28 / 255)
    static let placeholder = Color(red: 30 / 255, green: 31 / 255, blue: 37 / 255)
    static let primary = Color.white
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

/// A wide pill: white with dark words for the page's main action, a dark one beside it.
struct PillButtonStyle: ButtonStyle {
    var prominent = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .foregroundStyle(prominent ? Theme.background : Theme.primary)
            .frame(maxWidth: .infinity, minHeight: 46)
            .background(prominent ? Theme.primary : Theme.surface, in: Capsule())
            .opacity(configuration.isPressed ? 0.7 : 1)
    }
}
