import SwiftUI
import UIKit

/// Cover art, fetched once and kept in memory while the app runs.
actor ArtworkLoader {
    static let shared = ArtworkLoader()

    private nonisolated(unsafe) let cache = NSCache<NSURL, UIImage>()
    private var loading: [URL: Task<UIImage?, Never>] = [:]

    func image(_ url: URL) async -> UIImage? {
        if let image = cache.object(forKey: url as NSURL) { return image }
        if let task = loading[url] { return await task.value }
        let task = Task<UIImage?, Never> {
            guard let (data, _) = try? await URLSession.shared.data(from: url) else { return nil }
            return UIImage(data: data)?.preparingForDisplay()
        }
        loading[url] = task
        let image = await task.value
        loading[url] = nil
        if let image { cache.setObject(image, forKey: url as NSURL) }
        return image
    }

    nonisolated func cached(_ url: URL) -> UIImage? {
        cache.object(forKey: url as NSURL)
    }
}

/// A square of cover art, with a quiet placeholder while it loads.
struct ArtworkView: View {
    let url: URL?
    var cornerRadius: CGFloat = Theme.artRadius
    var circle = false

    @State private var image: UIImage?

    var body: some View {
        Color.clear
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let image = image ?? url.flatMap({ ArtworkLoader.shared.cached($0) }) {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    Theme.placeholder.overlay {
                        Image(systemName: "music.note").font(.title2).foregroundStyle(Theme.tertiary)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: circle ? 10_000 : cornerRadius, style: .continuous))
            .task(id: url) {
                image = nil
                guard let url else { return }
                image = await ArtworkLoader.shared.image(url)
            }
            .accessibilityHidden(true)
    }
}

/// The colour the lyrics and the Now Playing sheet take from the cover: its most vivid colour,
/// brightened until it reads on the dark background, as the desktop's lyrics accent does.
enum Accent {
    static func of(_ image: UIImage) -> Color? {
        guard let cg = image.cgImage else { return nil }
        let side = 24
        var pixels = [UInt8](repeating: 0, count: side * side * 4)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ) else { return false }
            context.interpolationQuality = .medium
            context.draw(cg, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return nil }

        // Buckets of hue (12) by saturation (2); the fullest vivid bucket wins.
        var weight = [Double](repeating: 0, count: 24)
        var sums = [(h: Double, s: Double, b: Double)](repeating: (0, 0, 0), count: 24)
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let color = UIColor(red: CGFloat(pixels[i]) / 255, green: CGFloat(pixels[i + 1]) / 255, blue: CGFloat(pixels[i + 2]) / 255, alpha: 1)
            var h: CGFloat = 0, s: CGFloat = 0, b: CGFloat = 0
            color.getHue(&h, saturation: &s, brightness: &b, alpha: nil)
            guard s > 0.2, b > 0.15 else { continue }
            let bucket = min(11, Int(h * 12)) * 2 + (s > 0.55 ? 1 : 0)
            let w = Double(s * s) * Double(0.3 + b)
            weight[bucket] += w
            sums[bucket].h += Double(h) * w
            sums[bucket].s += Double(s) * w
            sums[bucket].b += Double(b) * w
        }
        guard let best = weight.indices.max(by: { weight[$0] < weight[$1] }), weight[best] > 0.5 else { return nil }
        let w = weight[best]
        let hue = sums[best].h / w
        let saturation = min(0.75, sums[best].s / w)
        // Bright enough for 4.5:1 on the near-black background.
        let brightness = max(0.9, sums[best].b / w)
        return Color(hue: hue, saturation: saturation, brightness: brightness)
    }

    /// A second colour for a duet's other voice: the accent's hue turned a third of the way round.
    static func companion(of color: Color) -> Color {
        var h: CGFloat = 0, s: CGFloat = 0, b: CGFloat = 0
        UIColor(color).getHue(&h, saturation: &s, brightness: &b, alpha: nil)
        guard s > 0.05 else { return Theme.secondary }
        return Color(hue: (h + 0.33).truncatingRemainder(dividingBy: 1), saturation: s, brightness: b)
    }
}
