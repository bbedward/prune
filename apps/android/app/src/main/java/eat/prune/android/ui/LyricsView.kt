package eat.prune.android.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CenterFocusStrong
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import eat.prune.android.core.LyricRow
import eat.prune.android.core.Lyrics
import eat.prune.android.core.LyricsTiming
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.roundToInt
import kotlin.math.sin

/** The desktop's lyrics, on a phone: what isn't sung rests smaller and dimmer. */
private const val INACTIVE_SCALE = 0.8f
private const val INACTIVE_ALPHA = 0.4f
/** A lit line's not-yet-sung text. */
private const val REST_ALPHA = 0.35f

/**
 * Synced lyrics: the line being sung is full size and white, its words fill in as they are sung,
 * and the view keeps it centred. Scrolling stops following until "Follow" is tapped; tapping a
 * line seeks to it. Duet voices take sides, backing vocals are smaller.
 */
@Composable
fun LyricsView(lyrics: Lyrics?, trackId: String, position: State<Double>, onSeek: (Double) -> Unit, modifier: Modifier = Modifier) {
    when {
        lyrics == null || lyrics.videoId != trackId -> Centered(modifier) {
            CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
        }
        lyrics.instrumental -> Message("Instrumental", modifier)
        !lyrics.found || (lyrics.synced.isEmpty() && lyrics.plain.isBlank()) -> Message("No lyrics for this song", modifier)
        lyrics.synced.isEmpty() -> PlainLyrics(lyrics, modifier)
        else -> SyncedLyrics(lyrics, position, onSeek, modifier)
    }
}

@Composable
private fun Message(text: String, modifier: Modifier) = Centered(modifier) {
    Text(text, style = MaterialTheme.typography.titleMedium, color = Palette.muted)
}

@Composable
private fun PlainLyrics(lyrics: Lyrics, modifier: Modifier) {
    Column(modifier.fillMaxSize().fadingEdges().verticalScroll(rememberScrollState()).padding(horizontal = Space.xl, vertical = Space.xxl)) {
        Text(lyrics.plain.trim(), style = LyricsText.copy(fontSize = LyricsText.fontSize * 0.75f, lineHeight = LyricsText.lineHeight * 0.8f), color = Palette.foreground.copy(alpha = 0.85f))
        Credit(lyrics)
    }
}

@Composable
private fun Credit(lyrics: Lyrics) {
    if (lyrics.credit.isEmpty()) return
    Text("Lyrics from ${lyrics.credit}", color = Palette.faint, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = Space.xl))
}

@Composable
private fun SyncedLyrics(lyrics: Lyrics, position: State<Double>, onSeek: (Double) -> Unit, modifier: Modifier) {
    val rows = remember(lyrics) { LyricsTiming.rows(lyrics.synced) }
    val centred by remember(rows) { derivedStateOf { LyricsTiming.centred(rows, position.value + 0.15) } }
    val list = rememberLazyListState()
    var following by remember(lyrics) { mutableStateOf(true) }
    LaunchedEffect(list) {
        list.interactionSource.interactions.collect { if (it is DragInteraction.Start) following = false }
    }
    BoxWithConstraints(modifier.fillMaxSize()) {
        val half = with(LocalDensity.current) { (constraints.maxHeight / 2).toDp() }
        LaunchedEffect(centred, following, rows) {
            if (!following) return@LaunchedEffect
            centre(list, centred.coerceAtLeast(0))
        }
        LazyColumn(
            state = list,
            contentPadding = PaddingValues(top = half, bottom = half),
            modifier = Modifier.fillMaxSize().fadingEdges(),
        ) {
            itemsIndexed(rows, key = { index, _ -> index }) { index, row ->
                when (row) {
                    is LyricRow.Break -> BreakRow(row, position, index == centred)
                    is LyricRow.Line -> LineRow(row, lyrics, position, index == centred) {
                        following = true
                        onSeek(row.start)
                    }
                }
            }
            item(key = "credit") { Box(Modifier.padding(horizontal = Space.xl)) { Credit(lyrics) } }
        }
        if (!following) {
            SmallFloatingActionButton(
                onClick = { following = true },
                containerColor = LocalAccent.current,
                contentColor = Palette.onAccent,
                modifier = Modifier.align(Alignment.BottomEnd).padding(Space.l),
            ) { Icon(Icons.Rounded.CenterFocusStrong, "Follow playback") }
        }
    }
}

/** Scrolls the row's middle to the view's middle. */
private suspend fun centre(list: LazyListState, index: Int) {
    var item = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }
    if (item == null) {
        list.scrollToItem(index)
        item = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index } ?: return
    }
    val info = list.layoutInfo
    val middle = (info.viewportStartOffset + info.viewportEndOffset) / 2f
    val delta = item.offset + item.size / 2f - middle
    if (abs(delta) < 1f) return
    list.animateScrollBy(delta, spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessVeryLow * 3))
}

@Composable
private fun LineRow(row: LyricRow.Line, lyrics: Lyrics, position: State<Double>, centred: Boolean, onClick: () -> Unit) {
    val line = row.line
    val lit by remember(row) { derivedStateOf { LyricsTiming.lit(row, position.value) } }
    val active = lit || centred
    val scale by animateFloatAsState(if (active) 1f else INACTIVE_SCALE, tween(450), label = "scale")
    val alpha by animateFloatAsState(if (active) 1f else INACTIVE_ALPHA, tween(450), label = "alpha")
    // The accent fades out as the rest brightens, so a line that is done never flashes white.
    val glow = animateFloatAsState(if (active) 1f else 0f, tween(450), label = "glow")
    val glowing by remember { derivedStateOf { glow.value > 0f } }
    val right = lyrics.voices.size > 1 && lyrics.voices.indexOf(line.voice) % 2 == 1
    val style = if (line.background) LyricsText.copy(fontSize = LyricsText.fontSize * 0.62f, lineHeight = LyricsText.lineHeight * 0.66f) else LyricsText
    val align = if (right) TextAlign.End else TextAlign.Start
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    Box(
        Modifier
            .fillMaxWidth()
            .clickable(interactionSource = null, indication = null, onClick = onClick)
            .padding(horizontal = Space.xl, vertical = if (line.background) 2.dp else Space.s)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
                this.alpha = alpha
                transformOrigin = TransformOrigin(if (right) 1f else 0f, 0.5f)
            },
    ) {
        Text(
            line.text,
            style = style,
            color = Palette.foreground,
            textAlign = align,
            modifier = Modifier.fillMaxWidth().graphicsLayer { this.alpha = 1f - (1f - REST_ALPHA) * glow.value },
        )
        if (!glowing) return@Box
        Text(
            line.text,
            style = style,
            color = LocalAccent.current,
            textAlign = align,
            onTextLayout = { layout = it },
            modifier = Modifier
                .fillMaxWidth()
                .graphicsLayer {
                    compositingStrategy = CompositingStrategy.Offscreen
                    this.alpha = glow.value
                }
                .drawWithContent {
                    drawContent()
                    val text = layout ?: return@drawWithContent
                    val sung = LyricsTiming.swept(line, row.end, position.value)
                    eraseUnsung(text, sung, size)
                },
        )
    }
}

/** Clears the overlay's text after `sung` characters, with a soft edge at the sweep. */
private fun androidx.compose.ui.graphics.drawscope.DrawScope.eraseUnsung(text: TextLayoutResult, sung: Double, size: Size) {
    val length = text.layoutInput.text.length
    if (sung >= length) return
    if (length == 0) return
    val at = floor(sung).toInt().coerceIn(0, length - 1)
    val box = text.getBoundingBox(at)
    val x = box.left + (box.width * (sung - at)).toFloat()
    val current = text.getLineForOffset(at)
    val lead = (box.height * 0.45f).coerceAtLeast(1f)
    val top = text.getLineTop(current)
    val bottom = text.getLineBottom(current)
    val lineRight = maxOf(text.getLineRight(current), size.width)
    drawRect(
        Brush.horizontalGradient(0f to Color.Transparent, 1f to Color.Black, startX = x - lead, endX = x + lead),
        topLeft = Offset(x - lead, top),
        size = Size(2 * lead, bottom - top),
        blendMode = BlendMode.DstOut,
    )
    drawRect(Color.Black, topLeft = Offset(x + lead, top), size = Size((lineRight - x - lead).coerceAtLeast(0f), bottom - top), blendMode = BlendMode.DstOut)
    if (current + 1 < text.lineCount) {
        val below = text.getLineTop(current + 1)
        drawRect(Color.Black, topLeft = Offset(0f, below), size = Size(size.width, size.height - below), blendMode = BlendMode.DstOut)
    }
}

/**
 * An instrumental break: the desktop's ring (DCommon's `DCircularWavyProgress`), a wave that fills
 * clockwise from the top as the break passes, drifting while it plays, then a gap and a flat track.
 * In the accent while it is the current line, a faint grey otherwise.
 */
@Composable
private fun BreakRow(row: LyricRow.Break, position: State<Double>, centred: Boolean) {
    val accent = LocalAccent.current
    val resting = Palette.foreground.copy(alpha = 0.4f)
    val wave by animateColorAsState(if (centred) accent else resting, tween(450), label = "wave")
    val track by animateColorAsState(if (centred) accent.copy(alpha = REST_ALPHA) else resting, tween(450), label = "track")
    val scale by animateFloatAsState(if (centred) 1f else 0.8f, tween(450), label = "breakScale")
    Box(
        Modifier
            .padding(horizontal = Space.xl, vertical = Space.s)
            .size(RING_SIZE)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
                transformOrigin = TransformOrigin(0f, 0.5f)
            }
            .drawBehind {
                val progress = ((position.value - row.start) / (row.end - row.start)).coerceIn(0.0, 1.0).toFloat()
                // One turn of the wave a second, with the playback position: still while paused.
                val phase = if (centred) (2 * PI * (position.value - floor(position.value))).toFloat() else 0f
                drawRing(progress, phase, track, wave)
            },
    )
}

private val RING_SIZE = 34.dp

/** The ring of [BreakRow] filling this scope's square, as the desktop's `shapes::ring`. */
private fun DrawScope.drawRing(progress: Float, phase: Float, track: Color, wave: Color) {
    val side = size.minDimension
    val stroke = 4.dp.toPx()
    val gap = 4.dp.toPx()
    val centre = side / 2
    val radius = (side - stroke) / 2
    if (radius <= 0f) return
    val tau = (2 * PI).toFloat()
    val amplitude = if (progress <= 0.1f || progress >= 0.95f) 0f else 1.6.dp.toPx()
    val waves = maxOf(5f, (tau * radius / 15.dp.toPx()).roundToInt().toFloat())
    val top = -0.25f * tau
    val sweep = progress * tau
    val reach = sweep * radius
    val clearance = if (sweep > 0f) 2 * minOf(reach, stroke / 2) + minOf(reach, gap) else 0f
    val start = sweep + clearance / radius
    val stop = tau - clearance / radius
    // About a point and a half between samples along the ring.
    fun arc(from: Float, to: Float, r: (Float) -> Float): Path {
        val steps = maxOf(2, ceil((to - from) * radius / 1.5f).toInt())
        return Path().apply {
            for (n in 0..steps) {
                val t = from + (to - from) * n / steps
                val x = centre + r(t) * cos(top + t)
                val y = centre + r(t) * sin(top + t)
                if (n == 0) moveTo(x, y) else lineTo(x, y)
            }
        }
    }
    val line = Stroke(width = stroke, cap = StrokeCap.Round)
    if (stop > start) {
        val closed = sweep <= 0f
        val path = arc(start, if (closed) tau - tau / 256 else stop) { radius }
        if (closed) path.close()
        drawPath(path, track, style = line)
    }
    if (sweep > 0f) {
        drawPath(arc(0f, sweep) { t -> radius - amplitude + amplitude * cos(waves * t - phase) }, wave, style = line)
    }
}

/** Fades the top and bottom of a scrolling view. */
fun Modifier.fadingEdges(): Modifier = graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }.drawWithContent {
    drawContent()
    val fade = (size.height * 0.12f).coerceAtMost(96.dp.toPx())
    drawRect(Brush.verticalGradient(0f to Color.Transparent, 1f to Color.Black, startY = 0f, endY = fade), size = Size(size.width, fade), blendMode = BlendMode.DstIn)
    drawRect(
        Brush.verticalGradient(0f to Color.Black, 1f to Color.Transparent, startY = size.height - fade, endY = size.height),
        topLeft = Offset(0f, size.height - fade),
        size = Size(size.width, fade),
        blendMode = BlendMode.DstIn,
    )
}

/** Keeps the screen on while [on]: reading along to lyrics shouldn't need a tap every 30 seconds. */
@Composable
fun KeepScreenOn(on: Boolean) {
    val view = LocalView.current
    DisposableEffect(view, on) {
        view.keepScreenOn = on
        onDispose { view.keepScreenOn = false }
    }
}
