package eat.prune.android.ui

import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.Lyrics
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.RepeatOne
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.SkipPrevious
import androidx.compose.material.icons.rounded.ThumbDown
import androidx.compose.material.icons.rounded.ThumbUp
import androidx.compose.material.icons.outlined.ThumbDown
import androidx.compose.material.icons.outlined.ThumbUp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.util.lerp
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import eat.prune.android.core.sizedArt
import kotlin.math.roundToInt
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.AsyncImage
import eat.prune.android.App
import eat.prune.android.core.Like
import eat.prune.android.core.LyricsChoice
import eat.prune.android.core.PlayerCommand
import eat.prune.android.core.PlayerState
import eat.prune.android.core.Repeat
import eat.prune.android.core.art
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** The playing bar's height, its progress line included. */
val MINI_PLAYER_HEIGHT = 62.dp

/** The playing track above the tabs, the top of [PlayerPanel], which draws its art and words. */
@Composable
private fun MiniPlayer(state: PlayerState, sheet: NowPlayingSheet, open: () -> Unit, modifier: Modifier) {
    val track = state.track ?: return
    val position by rememberPosition(state)
    val duration = state.duration ?: track.duration ?: 0.0
    Column(modifier.fillMaxWidth().height(MINI_PLAYER_HEIGHT).clickable(onClick = open)) {
        LinearProgressIndicator(
            progress = { if (duration > 0) (position / duration).toFloat() else 0f },
            color = Palette.foreground,
            trackColor = Palette.line,
            drawStopIndicator = {},
            gapSize = 0.dp,
            modifier = Modifier.fillMaxWidth().height(2.dp),
        )
        Row(Modifier.fillMaxWidth().height(60.dp).padding(start = Space.m, end = Space.xs), verticalAlignment = Alignment.CenterVertically) {
            Spacer(Modifier.size(44.dp).spot(sheet.bar.art))
            Column(Modifier.weight(1f).padding(horizontal = Space.m)) {
                Text(track.title, style = BAR_TITLE, maxLines = 1, modifier = Modifier.fillMaxWidth().spot(sheet.bar.title).alpha(0f))
                Text(track.artistLine, style = BAR_ARTIST, maxLines = 1, modifier = Modifier.fillMaxWidth().spot(sheet.bar.artist).alpha(0f))
            }
            PlayPause(state, Modifier.size(48.dp), iconSize = 30.dp)
            IconButton(onClick = { App.core.player(PlayerCommand.next) }, enabled = state.canNext) { Icon(Icons.Rounded.SkipNext, "Next", modifier = Modifier.size(28.dp)) }
        }
    }
}

@Composable
private fun PlayPause(state: PlayerState, modifier: Modifier, iconSize: androidx.compose.ui.unit.Dp, filled: Boolean = false) {
    Box(
        modifier
            .clip(CircleShape)
            .background(if (filled) Palette.foreground else Color.Transparent)
            .clickable { App.core.player(PlayerCommand.playPause) },
        contentAlignment = Alignment.Center,
    ) {
        val tint = if (filled) Palette.background else Palette.foreground
        if (state.buffering && state.playing) {
            CircularProgressIndicator(color = tint, strokeWidth = 2.dp, modifier = Modifier.size(iconSize * 0.8f))
        } else {
            Icon(if (state.playing) Icons.Rounded.Pause else Icons.Rounded.PlayArrow, if (state.playing) "Pause" else "Play", tint = tint, modifier = Modifier.size(iconSize))
        }
    }
}

/** How fast (px/s) a swipe has to be to open or close Now Playing wherever the finger let go. */
private const val SHEET_FLING = 1000f

/** Where Now Playing is, from 0 (open) to 1 (the playing bar). A finger moves it; letting go settles it. */
@Stable
class NowPlayingSheet(private val scope: CoroutineScope) {
    var closed by mutableFloatStateOf(1f)
        private set
    val shown by derivedStateOf { closed < 1f }
    /** How far the panel's top travels, in px: from the playing bar to the top of the screen. */
    var height by mutableFloatStateOf(0f)
    /** The panel, and where the art and the words are in the playing bar and in Now Playing. */
    internal var panel: LayoutCoordinates? = null
    internal val bar = Spots()
    internal val full = Spots()
    private var target = false
    private var settling: Job? = null

    fun drag(dy: Float) {
        if (height <= 0f) return
        settling?.cancel()
        closed = (closed + dy / height).coerceIn(0f, 1f)
    }

    /** Settles where the finger let go: a fling decides, otherwise the nearer end. Returns whether it opens. */
    fun release(velocity: Float): Boolean {
        val open = when {
            velocity < -SHEET_FLING -> true
            velocity > SHEET_FLING -> false
            else -> closed < 0.5f
        }
        settle(open, velocity)
        return open
    }

    fun settle(open: Boolean, velocity: Float = 0f) {
        if (open == target && settling?.isActive == true) return
        target = open
        settling?.cancel()
        val to = if (open) 0f else 1f
        if (closed == to) return
        val speed = if (height > 0f) velocity / height else 0f
        settling = scope.launch {
            animate(closed, to, speed, spring(stiffness = Spring.StiffnessMediumLow)) { value, _ -> closed = value.coerceIn(0f, 1f) }
        }
    }
}

/** Where an element of the playing bar or of Now Playing is laid out, for [PlayerPanel] to draw it there. */
@Stable
internal class Spot {
    var at by mutableStateOf<LayoutCoordinates?>(null)
    var size by mutableStateOf(IntSize.Zero)
    /** Gone from the screen though still laid out, as the art is while the lyrics show. */
    var hidden by mutableStateOf(false)
    val live: LayoutCoordinates? get() = at?.takeIf { !hidden && it.isAttached && size.width > 0 }
}

internal class Spots {
    val art = Spot()
    val title = Spot()
    val artist = Spot()
}

private fun Modifier.spot(spot: Spot) = onGloballyPositioned {
    spot.at = it
    spot.size = it.size
}

private val BAR_TITLE @Composable get() = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold)
private val BAR_ARTIST @Composable get() = MaterialTheme.typography.bodyMedium
private val FULL_TITLE @Composable get() = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold)
private val FULL_ARTIST @Composable get() = MaterialTheme.typography.bodyLarge

/**
 * Draws this where `bar` is in the playing bar and moves it to where `full` is in Now Playing as the
 * panel opens, growing from `ratio` of its full size (from the spots' widths when null). Text is laid
 * out wide enough at each end to cut off where the placeholder does. Without a `full` spot (the
 * lyrics instead of the art) it stays and fades with the bar. `words` leave the art's side early on and
 * keep below the art as it grows, moved together with the title.
 */
private fun Modifier.morph(sheet: NowPlayingSheet, bar: Spot, full: Spot, ratio: Float?, square: Boolean, corners: Pair<Dp, Dp>? = null, words: Boolean = false) =
    layout { measurable, _ ->
        val from = bar.live
        val to = full.live?.takeIf { sheet.shown }
        val panel = sheet.panel?.takeIf { it.isAttached }
        val opened = if (to != null) 1f - sheet.closed else 0f
        val fromWidth = bar.size.width.toFloat()
        val scaleAtBar = ratio ?: if (to != null) fromWidth / full.size.width else 1f
        val width = lerp(fromWidth / scaleAtBar, full.size.width.toFloat(), opened).roundToInt().coerceAtLeast(1)
        val placeable = measurable.measure(if (square) Constraints.fixed(width, width) else Constraints(minWidth = width, maxWidth = width))
        layout(placeable.width, placeable.height) {
            placeable.placeWithLayer(0, 0) {
                // The spots may have left the screen since they were measured (Now Playing closing).
                fun LayoutCoordinates.inPanel() = takeIf { it.isAttached && panel?.isAttached == true }?.let { panel?.localPositionOf(it, Offset.Zero) }
                val start = from?.inPanel() ?: Offset.Zero
                val end = to?.inPanel() ?: start
                val scale = lerp(scaleAtBar, 1f, opened)
                transformOrigin = TransformOrigin(0f, 0f)
                scaleX = scale
                scaleY = scale
                translationX = lerp(start.x, end.x, opened)
                translationY = lerp(start.y, end.y, opened) + if (words && panel != null) below(panel, sheet, opened) else 0f
                alpha = when {
                    from == null -> 0f
                    to == null -> (1f - (1f - sheet.closed) * 4f).coerceIn(0f, 1f)
                    else -> 1f
                }
                if (corners != null) {
                    shape = RoundedCornerShape(lerp(corners.first.toPx(), corners.second.toPx(), opened) / scale)
                    clip = true
                }
            }
        }
    }

/**
 * How much further down than their straight paths the words go at `opened` to keep the title below the
 * growing art. They leave the bar art's side over the first sixth of the way.
 */
private fun below(panel: LayoutCoordinates, sheet: NowPlayingSheet, opened: Float): Float {
    if (!panel.isAttached) return 0f
    val barArt = sheet.bar.art.live ?: return 0f
    val fullArt = sheet.full.art.live ?: return 0f
    val barTitle = sheet.bar.title.live ?: return 0f
    val fullTitle = sheet.full.title.live ?: return 0f
    fun y(of: LayoutCoordinates) = panel.localPositionOf(of, Offset.Zero).y
    val artBottom = lerp(y(barArt) + barArt.size.height, y(fullArt) + fullArt.size.height, opened)
    // From just under the bar's art to as far as the title ends up below the big art.
    val gap = lerp(barArt.size.height * 0.15f, y(fullTitle) - (y(fullArt) + fullArt.size.height), opened)
    val leave = (opened / 0.16f).coerceIn(0f, 1f).let { it * it * (3 - 2 * it) }
    return leave * (artBottom + gap - lerp(y(barTitle), y(fullTitle), opened)).coerceAtLeast(0f)
}

/**
 * The playing bar that grows into Now Playing under the finger and shrinks back: its top follows the
 * finger, the bar's art grows into the big art, and the bar fades as the full player fades in.
 */
@Composable
fun PlayerPanel(state: PlayerState, sheet: NowPlayingSheet, open: () -> Unit, close: () -> Unit, release: (Float) -> Unit) {
    val track = state.track ?: return
    // Loaded at the size it is shown open, so it stays sharp; the bar shows it scaled down.
    val pixels = LocalWindowInfo.current.containerSize.width.coerceIn(544, 1200)
    val small = state.artUrl ?: track.thumbnails.art(544)
    val art = state.artUrl?.let { sizedArt(it, pixels) } ?: track.thumbnails.art(pixels)
    val bar = Palette.raised
    val screen = Palette.background
    Box(
        Modifier
            .fillMaxSize()
            .graphicsLayer { translationY = sheet.closed * sheet.height }
            .drawBehind { drawRect(lerp(screen, bar, sheet.closed)) }
            .onPlaced { sheet.panel = it }
            .draggable(rememberDraggableState(sheet::drag), Orientation.Vertical, onDragStopped = { release(it) }),
    ) {
        MiniPlayer(state, sheet, open, Modifier.graphicsLayer { alpha = ((sheet.closed - 0.75f) / 0.25f).coerceIn(0f, 1f) })
        if (sheet.shown) {
            Box(Modifier.fillMaxSize().graphicsLayer { alpha = ((0.7f - sheet.closed) / 0.7f).coerceIn(0f, 1f) }) {
                NowPlaying(state, sheet, onClose = close)
            }
        }
        val titleStyle = FULL_TITLE
        val artistStyle = FULL_ARTIST
        val titleRatio = BAR_TITLE.fontSize.value / titleStyle.fontSize.value
        val artistRatio = BAR_ARTIST.fontSize.value / artistStyle.fontSize.value
        Text(track.title, style = titleStyle, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.morph(sheet, sheet.bar.title, sheet.full.title, titleRatio, square = false, words = true))
        Text(
            track.artistLine,
            style = artistStyle,
            color = Palette.muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.morph(sheet, sheet.bar.artist, sheet.full.artist, artistRatio, square = false, words = true),
        )
        Artwork(
            art,
            Modifier.morph(sheet, sheet.bar.art, sheet.full.art, ratio = null, square = true, corners = 4.dp to 12.dp),
            RectangleShape,
            pixels = pixels,
            orElse = small,
        )
    }
}

/** The whole screen for what's playing: art or lyrics, the seek bar and every control. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun NowPlaying(state: PlayerState, sheet: NowPlayingSheet, onClose: () -> Unit) {
    val track = state.track ?: return
    val nav = LocalNavigator.current
    val showLyrics = nav.lyrics
    var showQueue by remember { mutableStateOf(false) }
    val lyrics by App.core.lyrics.collectAsStateWithLifecycle()
    val position = rememberPosition(state)
    val art = state.artUrl ?: track.thumbnails.art(544)
    BackHandler(onBack = onClose)
    KeepScreenOn(showLyrics && state.playing)
    // The panel draws the art over this screen; with the lyrics up it has nowhere to go.
    SideEffect { sheet.full.art.hidden = showLyrics }
    Box(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .clickable(interactionSource = null, indication = null) {},
    ) {
        if (art != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            AsyncImage(
                art,
                null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize().blur(80.dp).graphicsLayer { alpha = 0.28f },
            )
        }
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
            Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = Space.xs), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = onClose) { Icon(Icons.Rounded.KeyboardArrowDown, "Close", modifier = Modifier.size(30.dp)) }
                Text(
                    track.albumName ?: "Now playing",
                    style = MaterialTheme.typography.labelLarge,
                    color = Palette.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f).padding(horizontal = Space.s),
                )
                if (showLyrics) LyricsSources() else IconButton(onClick = { showQueue = true }) { Icon(Icons.AutoMirrored.Rounded.QueueMusic, "Queue") }
            }
            Crossfade(showLyrics, Modifier.weight(1f), label = "art") { lyricsShown ->
                if (lyricsShown) {
                    LyricsView(lyrics, track.id, position, onSeek = { App.core.player(PlayerCommand.seek(it)) }, Modifier.fillMaxSize())
                } else {
                    Box(Modifier.fillMaxSize().padding(horizontal = Space.xl), contentAlignment = Alignment.Center) {
                        // The panel draws the art here, so it can grow from the playing bar's.
                        Box(Modifier.fillMaxWidth().aspectRatio(1f).spot(sheet.full.art))
                    }
                }
            }
            Column(Modifier.padding(horizontal = Space.xl)) {
                Row(Modifier.fillMaxWidth().padding(top = Space.l), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        // The panel draws the words here, so they can move from the playing bar's.
                        Text(track.title, style = FULL_TITLE, maxLines = 1, modifier = Modifier.fillMaxWidth().spot(sheet.full.title).alpha(0f))
                        Text(track.artistLine, style = FULL_ARTIST, maxLines = 1, modifier = Modifier.fillMaxWidth().spot(sheet.full.artist).alpha(0f))
                    }
                    IconButton(onClick = { App.core.player(PlayerCommand.toggleDislike) }) {
                        Icon(if (track.like == Like.Dislike) Icons.Rounded.ThumbDown else Icons.Outlined.ThumbDown, "Dislike")
                    }
                    IconButton(onClick = { App.core.player(PlayerCommand.toggleLike) }) {
                        Icon(if (track.like == Like.Like) Icons.Rounded.ThumbUp else Icons.Outlined.ThumbUp, "Like")
                    }
                }
                SeekBar(state, position.value)
                Row(
                    Modifier.fillMaxWidth().padding(vertical = Space.s),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = { App.core.player(PlayerCommand.toggleShuffle) }) {
                        Icon(Icons.Rounded.Shuffle, "Shuffle", tint = if (state.shuffle) LocalAccent.current else Palette.faint)
                    }
                    IconButton(onClick = { App.core.player(PlayerCommand.previous) }, modifier = Modifier.size(56.dp)) {
                        Icon(Icons.Rounded.SkipPrevious, "Previous", modifier = Modifier.size(40.dp))
                    }
                    PlayPause(state, Modifier.size(72.dp), iconSize = 40.dp, filled = true)
                    IconButton(onClick = { App.core.player(PlayerCommand.next) }, enabled = state.canNext, modifier = Modifier.size(56.dp)) {
                        Icon(Icons.Rounded.SkipNext, "Next", modifier = Modifier.size(40.dp))
                    }
                    IconButton(onClick = { App.core.player(PlayerCommand.cycleRepeat) }) {
                        Icon(
                            if (state.repeat == Repeat.One) Icons.Rounded.RepeatOne else Icons.Rounded.Repeat,
                            "Repeat",
                            tint = if (state.repeat == Repeat.None) Palette.faint else LocalAccent.current,
                        )
                    }
                }
                Row(Modifier.fillMaxWidth().padding(bottom = Space.m), horizontalArrangement = Arrangement.SpaceEvenly) {
                    Toggle(Icons.Rounded.Lyrics, "Lyrics", showLyrics) { nav.lyrics = !nav.lyrics }
                    Toggle(Icons.AutoMirrored.Rounded.QueueMusic, "Up next", false) { showQueue = true }
                }
            }
        }
        if (showQueue) QueueSheet(state) { showQueue = false }
    }
}

/** Picks where the lyrics come from, as the desktop's sources menu does. */
@Composable
private fun LyricsSources() {
    var open by remember { mutableStateOf(false) }
    var choices by remember { mutableStateOf<Pair<List<LyricsChoice>, String?>?>(null) }
    LaunchedEffect(open) {
        if (open) choices = runCatching { App.core.lyricsChoices() }.getOrNull() ?: (emptyList<LyricsChoice>() to null)
    }
    Box {
        IconButton(onClick = { open = true }) { Icon(Icons.Rounded.Tune, "Lyrics source") }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = Palette.raisedHigh) {
            val list = choices
            if (list == null) {
                DropdownMenuItem(text = { Text("Looking…", color = Palette.muted) }, onClick = {})
                return@DropdownMenu
            }
            if (list.first.isEmpty()) DropdownMenuItem(text = { Text("No other sources", color = Palette.muted) }, onClick = {})
            list.first.forEach { choice ->
                val detail = when (choice.sync) {
                    "word" -> "Word by word"
                    "line" -> "Line by line"
                    else -> "Not synced"
                }
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(choice.name)
                            Text(detail, color = Palette.muted, style = MaterialTheme.typography.bodySmall)
                        }
                    },
                    trailingIcon = { if (list.second == choice.source) Icon(Icons.Rounded.Check, null) },
                    onClick = {
                        App.core.chooseLyrics(choice.source)
                        open = false
                    },
                )
            }
        }
    }
}

@Composable
private fun Toggle(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, on: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(20.dp)).background(if (on) LocalAccent.current else Palette.raisedHigh.copy(alpha = 0.7f)).clickable(onClick = onClick)
            .padding(horizontal = Space.l, vertical = Space.s),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tint = if (on) Palette.onAccent else Palette.foreground
        Icon(icon, null, tint = tint, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(Space.s))
        Text(label, color = tint, style = MaterialTheme.typography.labelLarge)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SeekBar(state: PlayerState, position: Double) {
    val duration = state.duration ?: state.track?.duration ?: 0.0
    var dragging by remember { mutableStateOf<Float?>(null) }
    val shown = dragging?.toDouble() ?: position
    Column(Modifier.fillMaxWidth()) {
        Slider(
            value = if (duration > 0) (shown / duration).toFloat().coerceIn(0f, 1f) else 0f,
            onValueChange = { dragging = (it * duration).toFloat() },
            onValueChangeFinished = {
                dragging?.let { App.core.player(PlayerCommand.seek(it.toDouble())) }
                dragging = null
            },
            enabled = duration > 0,
            colors = SliderDefaults.colors(thumbColor = Palette.foreground, activeTrackColor = LocalAccent.current, inactiveTrackColor = Palette.line),
            thumb = {
                Box(Modifier.size(14.dp).clip(CircleShape).background(Palette.foreground))
            },
            track = { sliderState ->
                Box(Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)).background(Palette.line)) {
                    Box(Modifier.fillMaxWidth(sliderState.value).fillMaxHeight().background(LocalAccent.current))
                }
            },
            modifier = Modifier.fillMaxWidth().height(28.dp),
        )
        Row(Modifier.fillMaxWidth()) {
            Text(clock(shown), color = Palette.muted, style = MaterialTheme.typography.labelMedium)
            Spacer(Modifier.weight(1f))
            Text(clock(duration), color = Palette.muted, style = MaterialTheme.typography.labelMedium)
        }
    }
}
