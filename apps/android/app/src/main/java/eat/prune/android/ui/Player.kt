package eat.prune.android.ui

import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.animate
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.offset
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import kotlin.math.roundToInt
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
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

/** The playing track above the tabs: a tap or a swipe up opens Now Playing. */
@Composable
fun MiniPlayer(state: PlayerState, open: () -> Unit) {
    val track = state.track ?: return
    val position by rememberPosition(state)
    val duration = state.duration ?: track.duration ?: 0.0
    Column(
        Modifier
            .fillMaxWidth()
            .background(Palette.raised)
            .clickable(onClick = open)
            .pointerInput(open) {
                var dragged = 0f
                detectVerticalDragGestures(
                    onDragStart = { dragged = 0f },
                    onDragEnd = { if (dragged < -OPEN_DRAG.toPx()) open() },
                ) { change, dy ->
                    change.consume()
                    dragged += dy
                }
            },
    ) {
        LinearProgressIndicator(
            progress = { if (duration > 0) (position / duration).toFloat() else 0f },
            color = Palette.foreground,
            trackColor = Palette.line,
            drawStopIndicator = {},
            gapSize = 0.dp,
            modifier = Modifier.fillMaxWidth().height(2.dp),
        )
        Row(Modifier.fillMaxWidth().height(60.dp).padding(start = Space.m, end = Space.xs), verticalAlignment = Alignment.CenterVertically) {
            Artwork(state.artUrl ?: track.thumbnails.art(120), Modifier.size(44.dp), RoundedCornerShape(4.dp))
            Column(Modifier.weight(1f).padding(horizontal = Space.m)) {
                Text(track.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyLarge)
                Text(track.artistLine, maxLines = 1, overflow = TextOverflow.Ellipsis, color = Palette.muted, style = MaterialTheme.typography.bodyMedium)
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
        if (state.buffering && !state.playing) {
            CircularProgressIndicator(color = tint, strokeWidth = 2.dp, modifier = Modifier.size(iconSize * 0.8f))
        } else {
            Icon(if (state.playing) Icons.Rounded.Pause else Icons.Rounded.PlayArrow, if (state.playing) "Pause" else "Play", tint = tint, modifier = Modifier.size(iconSize))
        }
    }
}

/** How far the mini player is swiped up to open Now Playing. */
private val OPEN_DRAG = 24.dp

/** How far Now Playing is pulled down, or how fast (px/s), to close it. */
private val CLOSE_DRAG = 120.dp
private const val CLOSE_FLING = 1500f

/** The whole screen for what's playing: art or lyrics, the seek bar and every control. Pulled down, it closes. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NowPlaying(state: PlayerState, onClose: () -> Unit) {
    val track = state.track ?: return
    val nav = LocalNavigator.current
    val showLyrics = nav.lyrics
    var showQueue by remember { mutableStateOf(false) }
    val lyrics by App.core.lyrics.collectAsStateWithLifecycle()
    val position = rememberPosition(state)
    val art = state.artUrl ?: track.thumbnails.art(544)
    BackHandler(onBack = onClose)
    KeepScreenOn(showLyrics && state.playing)
    var pulled by remember { mutableFloatStateOf(0f) }
    val closeAt = with(LocalDensity.current) { CLOSE_DRAG.toPx() }
    Box(
        Modifier
            .fillMaxSize()
            .offset { IntOffset(0, pulled.roundToInt()) }
            .draggable(
                rememberDraggableState { pulled = (pulled + it).coerceAtLeast(0f) },
                Orientation.Vertical,
                onDragStopped = { velocity ->
                    if (pulled > closeAt || velocity > CLOSE_FLING) {
                        onClose()
                    } else {
                        animate(pulled, 0f) { value, _ -> pulled = value }
                    }
                },
            )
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
                        Artwork(art, Modifier.fillMaxWidth().aspectRatio(1f), RoundedCornerShape(12.dp))
                    }
                }
            }
            Column(Modifier.padding(horizontal = Space.xl)) {
                Row(Modifier.fillMaxWidth().padding(top = Space.l), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(track.title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(track.artistLine, color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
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
