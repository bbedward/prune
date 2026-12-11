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

/// The accent a cover gives, the desktop's: its vivid colour (a saturation-weighted average that
/// prefers colourful, mid-bright pixels) at OKLab lightness 0.74 with 1.2× its chroma, reduced
/// until it fits in sRGB. The same song has the same accent on every device.
enum Accent {
    static func of(_ image: UIImage) -> Color? {
        guard let cg = image.cgImage else { return nil }
        let side = 32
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
        guard drawn, let vivid = vivid(pixels) else { return nil }
        let (r, g, b) = accent(from: vivid)
        return Color(.sRGB, red: r, green: g, blue: b)
    }

    /// The desktop's `vivid_color` over RGBA bytes.
    static func vivid(_ pixels: [UInt8]) -> (Double, Double, Double)? {
        var (r, g, b, w) = (0.0, 0.0, 0.0, 0.0)
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let (pr, pg, pb) = (Double(pixels[i]) / 255, Double(pixels[i + 1]) / 255, Double(pixels[i + 2]) / 255)
            let high = max(pr, pg, pb)
            let low = min(pr, pg, pb)
            let saturation = high > 0 ? (high - low) / high : 0
            let weight = saturation * saturation * (1 - abs(high - 0.6)) + 0.002
            r += pr * weight
            g += pg * weight
            b += pb * weight
            w += weight
        }
        return w > 0 ? (r / w, g / w, b / w) : nil
    }

    /// The desktop's album accent for a dark window.
    static func accent(from rgb: (Double, Double, Double)) -> (Double, Double, Double) {
        let (_, a, b) = oklab(rgb)
        var scale = 1.2
        for _ in 0..<24 {
            let out = srgb(lightness: 0.74, a: a * scale, b: b * scale)
            if [out.0, out.1, out.2].allSatisfy({ $0 >= -0.0005 && $0 <= 1.0005 }) {
                return (clamp(out.0), clamp(out.1), clamp(out.2))
            }
            scale *= 0.85
        }
        let grey = srgb(lightness: 0.74, a: 0, b: 0)
        return (clamp(grey.0), clamp(grey.1), clamp(grey.2))
    }

    private static func clamp(_ v: Double) -> Double { min(max(v, 0), 1) }

    private static func linear(_ c: Double) -> Double { c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4) }

    private static func gamma(_ c: Double) -> Double { c <= 0.0031308 ? 12.92 * c : 1.055 * pow(c, 1 / 2.4) - 0.055 }

    private static func oklab(_ rgb: (Double, Double, Double)) -> (Double, Double, Double) {
        let (r, g, b) = (linear(rgb.0), linear(rgb.1), linear(rgb.2))
        let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        return (
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s
        )
    }

    private static func srgb(lightness: Double, a: Double, b: Double) -> (Double, Double, Double) {
        let l = pow(lightness + 0.3963377774 * a + 0.2158037573 * b, 3)
        let m = pow(lightness - 0.1055613458 * a - 0.0638541728 * b, 3)
        let s = pow(lightness - 0.0894841775 * a - 1.2914855480 * b, 3)
        return (
            gamma(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
            gamma(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
            gamma(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s)
        )
    }

    /// A second colour for a duet's other voice: the accent's hue turned a third of the way round.
    static func companion(of color: Color) -> Color {
        var h: CGFloat = 0, s: CGFloat = 0, b: CGFloat = 0
        UIColor(color).getHue(&h, saturation: &s, brightness: &b, alpha: nil)
        guard s > 0.05 else { return Theme.secondary }
        return Color(hue: (h + 0.33).truncatingRemainder(dividingBy: 1), saturation: s, brightness: b)
    }
}
