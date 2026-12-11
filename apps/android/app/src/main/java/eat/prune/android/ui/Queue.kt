package eat.prune.android.ui

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DragHandle
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import eat.prune.android.App
import eat.prune.android.core.PlayerCommand
import eat.prune.android.core.PlayerState
import kotlin.math.roundToInt

private val ROW = 64.dp

/**
 * The queue in play order. Tap a track to play it, drag its handle to move it, the cross takes it out.
 * A move is shown while dragging and sent to the core when the finger lifts.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QueueSheet(state: PlayerState, dismiss: () -> Unit) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val list = rememberLazyListState()
    val rowPx = with(LocalDensity.current) { ROW.toPx() }
    var dragged by remember { mutableStateOf<Int?>(null) }
    var offset by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(Unit) { state.queueIndex?.let { list.scrollToItem((it - 1).coerceAtLeast(0)) } }
    val target = dragged?.let { (it + (offset / rowPx).roundToInt()).coerceIn(0, state.queue.lastIndex) }
    ModalBottomSheet(onDismissRequest = dismiss, sheetState = sheet, containerColor = Palette.raised, contentColor = Palette.foreground) {
        Row(Modifier.fillMaxWidth().padding(horizontal = Space.l, vertical = Space.s), verticalAlignment = Alignment.CenterVertically) {
            Text("Up next", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            Text("${state.queue.size} songs", color = Palette.muted, style = MaterialTheme.typography.bodyMedium)
        }
        LazyColumn(state = list, modifier = Modifier.fillMaxWidth().fillMaxHeight(0.85f)) {
            itemsIndexed(state.queue, key = { index, track -> "$index-${track.id}" }) { index, track ->
                val shift = when {
                    dragged == null || target == null || index == dragged -> 0f
                    index in (dragged!! + 1)..target -> -rowPx
                    index in target until dragged!! -> rowPx
                    else -> 0f
                }
                val moved by animateFloatAsState(shift, label = "shift")
                val playing = index == state.queueIndex
                Row(
                    Modifier
                        .fillMaxWidth()
                        .height(ROW)
                        .zIndex(if (index == dragged) 1f else 0f)
                        .graphicsLayer { translationY = if (index == dragged) offset else moved }
                        .background(if (index == dragged) Palette.raisedHigh else if (playing) Palette.raisedHigh.copy(alpha = 0.6f) else Palette.raised)
                        .clickable { App.core.player(PlayerCommand.jumpTo(index)) }
                        .padding(start = Space.l),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Artwork(track.thumbnails, 44.dp, shape = RoundedCornerShape(4.dp))
                    Column(Modifier.weight(1f).padding(horizontal = Space.m)) {
                        Text(track.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = if (playing) FontWeight.Bold else FontWeight.Medium)
                        Text(track.artistLine, maxLines = 1, overflow = TextOverflow.Ellipsis, color = Palette.muted, style = MaterialTheme.typography.bodyMedium)
                    }
                    if (!playing) {
                        IconButton(onClick = { App.core.player(PlayerCommand.removeFromQueue(index)) }) {
                            Icon(Icons.Rounded.Close, "Remove", tint = Palette.muted, modifier = Modifier.size(20.dp))
                        }
                    } else {
                        Spacer(Modifier.width(48.dp))
                    }
                    Box(
                        Modifier
                            .size(48.dp)
                            .pointerInput(index, state.queue.size) {
                                val count = state.queue.size
                                detectVerticalDragGestures(
                                    onDragStart = {
                                        dragged = index
                                        offset = 0f
                                    },
                                    onVerticalDrag = { change, amount ->
                                        change.consume()
                                        offset += amount
                                    },
                                    onDragEnd = {
                                        val from = dragged
                                        val to = from?.let { (it + (offset / rowPx).roundToInt()).coerceIn(0, count - 1) }
                                        if (from != null && to != null && from != to) App.core.player(PlayerCommand.moveInQueue(from, to))
                                        dragged = null
                                        offset = 0f
                                    },
                                    onDragCancel = {
                                        dragged = null
                                        offset = 0f
                                    },
                                )
                            },
                        contentAlignment = Alignment.Center,
                    ) { Icon(Icons.Rounded.DragHandle, "Move", tint = Palette.muted) }
                }
            }
        }
    }
}
