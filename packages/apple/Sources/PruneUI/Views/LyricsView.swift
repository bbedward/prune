import SwiftUI

/// The lyrics of what is playing, as the desktop's lyrics pane draws them: the line being sung
/// full size in the cover's accent, its words filling in as they are sung, the others smaller and
/// dimmer; duet voices on their own sides and colours, backing vocals smaller. The view keeps the
/// sung line centred until the lyrics are scrolled by hand; a tap on a line seeks to it.
struct LyricsView: View {
    @Environment(PruneStore.self) private var store
    let accent: Color

    var body: some View {
        content
            // Reading along shouldn't need a tap every 30 seconds: the phone stays awake while
            // the lyrics are open and the song is playing, and sleeps as usual once paused.
            .onChange(of: store.state?.isPlaying ?? false, initial: true) { _, playing in keepAwake(playing) }
            .onDisappear { keepAwake(false) }
    }

    private func keepAwake(_ on: Bool) {
        #if canImport(UIKit)
        UIApplication.shared.isIdleTimerDisabled = on
        #endif
    }

    @ViewBuilder private var content: some View {
        switch store.lyrics {
        case .none:
            message("Nothing is playing", symbol: "music.note")
        case .loading:
            ProgressView().controlSize(.large).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loaded(_, let result):
            if !result.found {
                message(result.error == nil ? "No lyrics for this song" : "Lyrics are unavailable", symbol: "text.page.slash", retry: true)
            } else if !result.synced.isEmpty {
                SyncedLyrics(result: result, accent: accent).id(result)
            } else if result.instrumental {
                message("Instrumental", symbol: "pianokeys")
            } else {
                PlainLyrics(result: result)
            }
        }
    }

    private func message(_ text: String, symbol: String, retry: Bool = false) -> some View {
        ContentUnavailableView {
            Label(text, systemImage: symbol)
        } actions: {
            if retry { Button("Try Again") { store.requestLyrics() }.buttonStyle(.bordered).tint(Theme.primary) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private enum Metrics {
    static let leadSize: CGFloat = 30
    static let backingSize: CGFloat = 21
    /// A line's scale while it is not being sung.
    static let inactiveScale: CGFloat = 0.8
    static let inactiveAlpha: Double = 0.4
    /// The alpha of a lit line's words not sung yet.
    static let restAlpha: Double = 0.35
    /// An instrumental break's ring: the lead line's size × 1.2, as the desktop's.
    static let ringSize: CGFloat = 36
    /// Seconds a line keeps its light after playback moves on.
    static let linger: Double = 0.5
    /// Seconds before its start that the view moves to a line.
    static let leadIn: Double = 0.25
    /// A gap longer than this between lines shows an instrumental break.
    static let breakGap: Double = 5
}

/// One row of the lyrics: a line, or the break between two.
private struct Row: Identifiable {
    enum Kind {
        case line(LyricLine, end: Double)
        case gap(start: Double, end: Double)
    }

    let id: Int
    let kind: Kind

    var start: Double {
        switch kind {
        case .line(let line, _): line.start
        case .gap(let start, _): start
        }
    }

    var end: Double {
        switch kind {
        case .line(_, let end): end
        case .gap(_, let end): end
        }
    }

    var isBacking: Bool {
        if case .line(let line, _) = kind { return line.background }
        return false
    }

    static func rows(_ lines: [LyricLine]) -> [Row] {
        var rows: [Row] = []
        let leads = lines.filter { !$0.background }
        if let first = leads.first, first.start > Metrics.breakGap {
            rows.append(Row(id: rows.count, kind: .gap(start: 0, end: first.start)))
        }
        for (i, line) in lines.enumerated() {
            let next = lines[(i + 1)...].first { !$0.background && $0.start > line.start }?.start
            let end = line.end > 0 ? line.end : (next ?? line.start + 5)
            rows.append(Row(id: rows.count, kind: .line(line, end: end)))
            if !line.background, let next, next - end > Metrics.breakGap {
                rows.append(Row(id: rows.count, kind: .gap(start: end, end: next)))
            }
        }
        return rows
    }
}

/// Where a row is relative to playback.
private enum Phase: Equatable {
    case before
    case lit(Double)
    case after
}

private struct SyncedLyrics: View {
    @Environment(PruneStore.self) private var store
    let result: LyricsResult
    let accent: Color
    private let rows: [Row]
    private let sides: [String: HorizontalAlignment]
    @State private var following = true

    init(result: LyricsResult, accent: Color) {
        self.result = result
        self.accent = accent
        rows = Row.rows(result.synced)
        var sides: [String: HorizontalAlignment] = [:]
        for (i, voice) in result.voiceOrder.enumerated() {
            sides[voice] = i % 2 == 0 ? .leading : .trailing
        }
        self.sides = result.voiceOrder.count > 1 ? sides : [:]
    }

    var body: some View {
        let playing = store.state?.isPlaying == true
        GeometryReader { geometry in
            ScrollViewReader { proxy in
                TimelineView(.animation(paused: !playing)) { context in
                    let position = store.position(at: context.date)
                    let centred = centredRow(at: position)
                    ScrollView {
                        VStack(alignment: .leading, spacing: 20) {
                            ForEach(rows) { row in
                                rowView(row, position: position, centred: centred)
                                    .id(row.id)
                            }
                            credit
                        }
                        .padding(.horizontal, 4)
                    }
                    .contentMargins(.vertical, geometry.size.height * 0.42, for: .scrollContent)
                    .scrollIndicators(.hidden)
                    .simultaneousGesture(DragGesture(minimumDistance: 12).onChanged { _ in following = false })
                    .onChange(of: centred) { _, row in
                        guard following, let row else { return }
                        withAnimation(.spring(duration: 0.7, bounce: 0.12)) { proxy.scrollTo(row, anchor: .center) }
                    }
                    .onAppear {
                        guard let centred else { return }
                        proxy.scrollTo(centred, anchor: .center)
                    }
                    .overlay(alignment: .bottom) {
                        if !following {
                            Button {
                                following = true
                                guard let centred else { return }
                                withAnimation(.spring(duration: 0.6)) { proxy.scrollTo(centred, anchor: .center) }
                            } label: {
                                Label("Follow", systemImage: "arrow.down.to.line")
                                    .font(.subheadline.weight(.semibold))
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 9)
                                    .background(.ultraThinMaterial, in: Capsule())
                            }
                            .buttonStyle(.plain)
                            .padding(.bottom, 8)
                            .transition(.opacity.combined(with: .scale(scale: 0.9)))
                        }
                    }
                    .animation(.snappy, value: following)
                }
            }
            .mask {
                LinearGradient(
                    stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.12),
                            .init(color: .black, location: 0.88), .init(color: .clear, location: 1)],
                    startPoint: .top, endPoint: .bottom
                )
            }
        }
        .accessibilityIdentifier("lyrics")
    }

    /// The row the view keeps centred: the last lead line (or break) that has started.
    private func centredRow(at position: Double) -> Int? {
        let ahead = position + Metrics.leadIn
        return rows.last { !$0.isBacking && $0.start <= ahead }?.id ?? rows.first?.id
    }

    private func phase(_ row: Row, at position: Double) -> Phase {
        if position < row.start - (row.isBacking ? 0 : 0.05) { return .before }
        if position >= row.end + Metrics.linger { return .after }
        return .lit(position)
    }

    @ViewBuilder
    private func rowView(_ row: Row, position: Double, centred: Int?) -> some View {
        switch row.kind {
        case .line(let line, let end):
            let side = sides[line.voice] ?? .leading
            let colour = side == .trailing ? Accent.companion(of: accent) : accent
            let phase = phase(row, at: position)
            LineView(line: line, end: end, side: side, colour: colour, phase: phase, centred: centred == row.id)
                .equatable()
                .frame(maxWidth: .infinity, alignment: Alignment(horizontal: side, vertical: .center))
                .contentShape(Rectangle())
                .onTapGesture {
                    following = true
                    store.send(.seek(line.start))
                }
                .accessibilityAddTraits(.isButton)
        case .gap(let start, let end):
            let progress = min(max((position - start) / max(end - start, 0.1), 0), 1)
            BreakView(progress: position >= start && position < end ? progress : nil, position: position, colour: accent)
        }
    }

    private var credit: some View {
        let name = result.attribution?.name.isEmpty == false ? result.attribution!.name : result.source
        return Text("Lyrics from \(name)")
            .font(.footnote)
            .foregroundStyle(Theme.tertiary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 24)
    }
}

/// One line. Only lit lines move with the clock; the rest compare equal frame to frame, so the
/// view redraws just the line being sung.
private struct LineView: View, Equatable {
    let line: LyricLine
    let end: Double
    let side: HorizontalAlignment
    let colour: Color
    let phase: Phase
    let centred: Bool

    static func == (a: LineView, b: LineView) -> Bool {
        a.line == b.line && a.side == b.side && a.colour == b.colour && a.phase == b.phase && a.centred == b.centred
    }

    private var size: CGFloat { line.background ? Metrics.backingSize : Metrics.leadSize }
    private var lit: Bool {
        if case .lit = phase { return true }
        return false
    }

    var body: some View {
        content
            .font(.system(size: size, weight: line.background ? .semibold : .bold))
            .multilineTextAlignment(side == .trailing ? .trailing : .leading)
            .scaleEffect(lit || centred ? 1 : Metrics.inactiveScale, anchor: side == .trailing ? .trailing : .leading)
            .animation(.spring(duration: 0.5, bounce: 0.2), value: lit || centred)
            .accessibilityLabel(line.text)
    }

    @ViewBuilder
    private var content: some View {
        switch phase {
        case .lit(let position) where !line.words.isEmpty:
            WordFlow(alignment: side) {
                ForEach(Array(words.enumerated()), id: \.offset) { _, word in
                    FilledWord(text: word.text, fill: word.fill(at: position), colour: colour)
                        .layoutValue(key: SpaceAfter.self, value: word.spaceAfter ? size * 0.27 : 0)
                }
            }
        case .lit:
            Text(line.text).foregroundStyle(colour)
        case .before, .after:
            Text(line.text).foregroundStyle(Theme.primary.opacity(Metrics.inactiveAlpha))
        }
    }

    private struct Word {
        let text: String
        let start: Double
        let end: Double
        let spaceAfter: Bool

        func fill(at position: Double) -> Double {
            min(max((position - start) / max(end - start, 0.05), 0), 1)
        }
    }

    private var words: [Word] {
        let words = line.words
        return words.indices.map { i in
            let word = words[i]
            let next = i + 1 < words.count ? words[i + 1] : nil
            let wordEnd = word.end > 0 ? word.end : (next?.start ?? end)
            let space = word.text.last?.isWhitespace == true || next?.text.first?.isWhitespace == true
            return Word(text: word.text.trimmingCharacters(in: .whitespaces), start: word.start, end: wordEnd, spaceAfter: space)
        }
    }
}

/// A word lit from the leading edge as far as it has been sung, with a soft edge.
private struct FilledWord: View {
    let text: String
    let fill: Double
    let colour: Color

    var body: some View {
        Text(text)
            .foregroundStyle(colour.opacity(Metrics.restAlpha))
            .overlay {
                Text(text)
                    .foregroundStyle(colour)
                    .mask {
                        let soft = 0.18
                        let edge = fill * (1 + soft)
                        LinearGradient(
                            stops: [.init(color: .black, location: max(0, edge - soft)), .init(color: .clear, location: min(1, max(edge, 0.0001)))],
                            startPoint: .leading, endPoint: .trailing
                        )
                    }
            }
            .shadow(color: colour.opacity(fill > 0 && fill < 1 ? 0.5 : 0), radius: 8)
            .offset(y: fill > 0 && fill < 1 ? -1.5 : 0)
    }
}

private struct SpaceAfter: LayoutValueKey {
    static let defaultValue: CGFloat = 0
}

/// Words laid out like text: left to right, wrapping, each row aligned to the voice's side.
private struct WordFlow: Layout {
    let alignment: HorizontalAlignment

    private struct Line {
        var items: [(index: Int, x: CGFloat)] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func lines(_ width: CGFloat, _ subviews: Subviews) -> [Line] {
        var lines: [Line] = [Line()]
        var x: CGFloat = 0
        for (index, view) in subviews.enumerated() {
            let size = view.sizeThatFits(.unspecified)
            if x > 0, x + size.width > width {
                lines.append(Line())
                x = 0
            }
            lines[lines.count - 1].items.append((index, x))
            lines[lines.count - 1].width = x + size.width
            lines[lines.count - 1].height = max(lines[lines.count - 1].height, size.height)
            x += size.width + view[SpaceAfter.self]
        }
        return lines
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        let lines = lines(width, subviews)
        let used = lines.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? used, height: lines.map(\.height).reduce(0, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for line in lines(bounds.width, subviews) {
            let inset = alignment == .trailing ? bounds.width - line.width : 0
            for item in line.items {
                subviews[item.index].place(at: CGPoint(x: bounds.minX + inset + item.x, y: y), proposal: .unspecified)
            }
            y += line.height
        }
    }
}

/// An instrumental break: the desktop's ring (DCommon's `DCircularWavyProgress`), a wave that fills
/// clockwise from the top as the break passes, drifting while it plays, then a gap and a flat track.
/// In the accent while it is the current line (`progress` set), a faint grey otherwise.
private struct BreakView: View {
    let progress: Double?
    let position: Double
    let colour: Color

    var body: some View {
        let lit = progress != nil
        let resting = Theme.primary.opacity(Metrics.inactiveAlpha)
        Canvas { context, size in
            // One turn of the wave a second, with the playback position: still while paused.
            let phase = lit ? 2 * Double.pi * (position - position.rounded(.down)) : 0
            BreakRing.draw(
                in: &context, side: min(size.width, size.height), progress: progress ?? 0, phase: phase,
                track: lit ? colour.opacity(Metrics.restAlpha) : resting, wave: lit ? colour : resting
            )
        }
        .frame(width: Metrics.ringSize, height: Metrics.ringSize)
        .scaleEffect(lit ? 1 : Metrics.inactiveScale, anchor: .leading)
        .padding(.vertical, 6)
        .animation(.easeOut(duration: 0.45), value: lit)
        .accessibilityHidden(true)
    }
}

/// The desktop's `shapes::ring`, drawn into a square of `side` points.
enum BreakRing {
    static let stroke: Double = 4
    static let gap: Double = 4
    static let wavelength: Double = 15
    static let amplitude: Double = 1.6

    static func draw(in context: inout GraphicsContext, side: Double, progress: Double, phase: Double, track: Color, wave: Color) {
        let centre = side / 2
        let radius = (side - stroke) / 2
        guard radius > 0 else { return }
        let tau = 2 * Double.pi
        let progress = min(max(progress, 0), 1)
        let amplitude = progress <= 0.1 || progress >= 0.95 ? 0 : Self.amplitude
        let waves = max(5, (tau * radius / wavelength).rounded())
        let top = -0.25 * tau
        let sweep = progress * tau
        let reach = sweep * radius
        let clearance = sweep > 0 ? 2 * min(reach, stroke / 2) + min(reach, gap) : 0
        let start = sweep + clearance / radius
        let stop = tau - clearance / radius
        // About a point and a half between samples along the ring.
        func arc(_ from: Double, _ to: Double, _ r: (Double) -> Double) -> Path {
            let steps = max(2, Int(((to - from) * radius / 1.5).rounded(.up)))
            var path = Path()
            for n in 0...steps {
                let t = from + (to - from) * Double(n) / Double(steps)
                let point = CGPoint(x: centre + r(t) * cos(top + t), y: centre + r(t) * sin(top + t))
                if n == 0 { path.move(to: point) } else { path.addLine(to: point) }
            }
            return path
        }
        let style = StrokeStyle(lineWidth: stroke, lineCap: .round)
        if stop > start {
            let closed = sweep <= 0
            var path = arc(start, closed ? tau - tau / 256 : stop) { _ in radius }
            if closed { path.closeSubpath() }
            context.stroke(path, with: .color(track), style: style)
        }
        if sweep > 0 {
            let path = arc(0, sweep) { t in radius - amplitude + amplitude * cos(waves * t - phase) }
            context.stroke(path, with: .color(wave), style: style)
        }
    }
}

/// Lyrics with no timing: the words, to read along.
private struct PlainLyrics: View {
    let result: LyricsResult

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(result.plain)
                    .font(.system(size: 24, weight: .bold))
                    .foregroundStyle(Theme.primary.opacity(0.85))
                    .lineSpacing(8)
                Text("Lyrics from \(result.attribution?.name ?? result.source)")
                    .font(.footnote)
                    .foregroundStyle(Theme.tertiary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 24)
        }
        .scrollIndicators(.hidden)
        .accessibilityIdentifier("lyrics")
    }
}
