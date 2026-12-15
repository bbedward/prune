package eat.prune.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.PlaylistAdd
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.Album
import androidx.compose.material.icons.rounded.Explicit
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.Radio
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import coil3.request.ImageRequest
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eat.prune.android.App
import eat.prune.android.core.AlbumSummary
import eat.prune.android.core.ArtistSummary
import eat.prune.android.core.Item
import eat.prune.android.core.PlayerCommand
import eat.prune.android.core.PlayerState
import eat.prune.android.core.PlaylistSummary
import eat.prune.android.core.QueueSource
import eat.prune.android.core.Shelf
import eat.prune.android.core.Thumbnail
import eat.prune.android.core.Track
import eat.prune.android.core.art

/** What a page has loaded so far. */
sealed interface Loaded<out T> {
    data object Loading : Loaded<Nothing>
    data class Failed(val message: String) : Loaded<Nothing>
    data class Done<T>(val value: T) : Loaded<T>
}

/** Pages already loaded, so that going back shows them at once. */
private object Pages {
    val cache = object : LinkedHashMap<String, Any?>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Any?>?) = size > 40
    }
}

/**
 * Loads `fetch` once per `key` (and again when `refresh` changes), keeping what it got for next time.
 * Pages are kept per account: signing in or out loads every page again (home, mixes, library)
 * instead of showing what the other account saw.
 */
@Suppress("UNCHECKED_CAST")
@Composable
fun <T> rememberLoad(key: String, refresh: Int = 0, fetch: suspend () -> T): State<Loaded<T>> {
    val account by App.core.account.collectAsStateWithLifecycle()
    @Suppress("NAME_SHADOWING")
    val key = "${account?.let { it.handle ?: it.name }.orEmpty()}|$key"
    val cached = Pages.cache[key]
    return produceState<Loaded<T>>(if (cached != null) Loaded.Done(cached as T) else Loaded.Loading, key, refresh) {
        if (cached != null && refresh == 0) return@produceState
        if (value !is Loaded.Done) value = Loaded.Loading
        value = runCatching { fetch() }.fold(
            onSuccess = {
                Pages.cache[key] = it
                Loaded.Done(it)
            },
            onFailure = { Loaded.Failed(it.message ?: "Something went wrong.") },
        )
    }
}

/** The playing position, moved on every frame while playing. */
@Composable
fun rememberPosition(state: PlayerState): State<Double> {
    return produceState(state.positionAt(), state) {
        value = state.positionAt()
        if (!state.playing || state.rate <= 0) return@produceState
        while (true) withFrameMillis { value = state.positionAt() }
    }
}

/** `3:07`, or `1:02:03`. */
fun clock(seconds: Double?): String {
    val total = (seconds ?: 0.0).coerceAtLeast(0.0).toLong()
    val h = total / 3600
    val m = (total % 3600) / 60
    val s = total % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}

/** What a track's menu and tap do, through the core. */
object Play {
    fun tracks(tracks: List<Track>, start: Int, source: QueueSource = QueueSource.None) =
        App.core.player(PlayerCommand.playTracks(tracks, start, source))
    fun radio(track: Track) = App.core.player(PlayerCommand.playRadio(track))
    fun next(track: Track) = App.core.player(PlayerCommand.playNext(listOf(track)))
    fun enqueue(tracks: List<Track>) = App.core.player(PlayerCommand.enqueue(tracks))
}

/**
 * `pixels` loads the image at that size instead of the size it is laid out at, for art that grows;
 * `orElse` is shown when `url` fails to load.
 */
@Composable
fun Artwork(
    url: String?,
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(6.dp),
    fallback: ImageVector = Icons.Rounded.MusicNote,
    pixels: Int? = null,
    orElse: String? = null,
) {
    Box(modifier.clip(shape).background(Palette.raisedHigh), contentAlignment = Alignment.Center) {
        Icon(fallback, null, tint = Palette.faint, modifier = Modifier.size(28.dp))
        if (url == null) return@Box
        var failed by remember(url) { mutableStateOf(false) }
        val shown = if (failed && orElse != null) orElse else url
        val context = LocalContext.current
        val model = remember(shown, pixels) { if (pixels == null) shown else ImageRequest.Builder(context).data(shown).size(pixels).build() }
        AsyncImage(model, null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize(), onError = { failed = true })
    }
}

@Composable
fun Artwork(thumbnails: List<Thumbnail>, size: Dp, modifier: Modifier = Modifier, shape: Shape = RoundedCornerShape(6.dp), fallback: ImageVector = Icons.Rounded.MusicNote) {
    val pixels = (size.value * 2.5f).toInt().coerceIn(120, 1200)
    Artwork(thumbnails.art(pixels), modifier.size(size), shape, fallback)
}

@Composable
fun TopBar(title: String, onBack: (() -> Unit)? = null, actions: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().height(56.dp).padding(horizontal = Space.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
        } else {
            Spacer(Modifier.width(Space.m))
        }
        Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        actions()
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        style = MaterialTheme.typography.titleLarge,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.padding(start = Space.l, end = Space.l, top = Space.xl, bottom = Space.m),
    )
}

@Composable
fun Centered(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Box(modifier.fillMaxSize().padding(Space.xl), contentAlignment = Alignment.Center) { content() }
}

@Composable
fun LoadingView() = Centered { CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(28.dp)) }

@Composable
fun FailedView(message: String, retry: () -> Unit) = Centered {
    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(Space.m)) {
        Text(message, color = Palette.muted, textAlign = TextAlign.Center)
        OutlinedButton(onClick = retry) { Text("Try again") }
    }
}

/** A page's three states: loading, failed with a retry, and its content. */
@Composable
fun <T> Page(loaded: Loaded<T>, retry: () -> Unit, content: @Composable (T) -> Unit) {
    when (loaded) {
        Loaded.Loading -> LoadingView()
        is Loaded.Failed -> FailedView(loaded.message, retry)
        is Loaded.Done -> content(loaded.value)
    }
}

/** A track in a list: tap plays it in its list, the menu queues it or starts its radio. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TrackRow(
    track: Track,
    onPlay: () -> Unit,
    modifier: Modifier = Modifier,
    number: Int? = null,
    playing: Boolean = false,
    showArt: Boolean = true,
    trailing: (@Composable () -> Unit)? = null,
) {
    var menu by remember { mutableStateOf(false) }
    val nav = LocalNavigator.current
    Row(
        modifier.fillMaxWidth().combinedClickable(onClick = onPlay, onLongClick = { menu = true }).padding(start = Space.l, end = Space.xs, top = Space.s, bottom = Space.s),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (number != null && !showArt) {
            Text(
                "$number",
                color = if (playing) LocalAccent.current else Palette.muted,
                textAlign = TextAlign.Center,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.width(28.dp),
            )
        } else if (showArt) {
            Artwork(track.thumbnails, 48.dp)
        }
        Spacer(Modifier.width(Space.m))
        Column(Modifier.weight(1f)) {
            Text(
                track.title,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyLarge,
                color = if (playing) LocalAccent.current else Palette.foreground,
                fontWeight = if (playing) FontWeight.Bold else FontWeight.Medium,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (track.explicit) {
                    Icon(Icons.Rounded.Explicit, "Explicit", tint = Palette.muted, modifier = Modifier.size(16.dp).padding(end = 2.dp))
                }
                Text(
                    listOfNotNull(track.artistLine.ifEmpty { null }, track.duration?.let(::clock)).joinToString(" • "),
                    color = Palette.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
        if (trailing != null) {
            trailing()
        } else {
            Box {
                IconButton(onClick = { menu = true }) { Icon(Icons.Rounded.MoreVert, "More", tint = Palette.muted) }
                TrackMenu(track, menu, { menu = false }, nav)
            }
        }
    }
}

@Composable
fun TrackMenu(track: Track, open: Boolean, dismiss: () -> Unit, nav: Navigator) {
    DropdownMenu(expanded = open, onDismissRequest = dismiss, containerColor = Palette.raisedHigh) {
        DropdownMenuItem(
            text = { Text("Play next") },
            leadingIcon = { Icon(Icons.AutoMirrored.Rounded.QueueMusic, null) },
            onClick = { Play.next(track); dismiss() },
        )
        DropdownMenuItem(
            text = { Text("Add to queue") },
            leadingIcon = { Icon(Icons.AutoMirrored.Rounded.PlaylistAdd, null) },
            onClick = { Play.enqueue(listOf(track)); dismiss() },
        )
        DropdownMenuItem(
            text = { Text("Start radio") },
            leadingIcon = { Icon(Icons.Rounded.Radio, null) },
            onClick = { Play.radio(track); dismiss() },
        )
        track.albumId?.let { id ->
            DropdownMenuItem(
                text = { Text("Go to album") },
                leadingIcon = { Icon(Icons.Rounded.Album, null) },
                onClick = { nav.go(Screen.Album(id)); dismiss() },
            )
        }
        track.artists.firstOrNull { it.id != null }?.let { artist ->
            DropdownMenuItem(
                text = { Text("Go to artist") },
                leadingIcon = { Icon(Icons.Rounded.Person, null) },
                onClick = { nav.go(Screen.Artist(artist.id!!)); dismiss() },
            )
        }
    }
}

/** A square card on a shelf: an album, a playlist, an artist (round) or a track. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Card(title: String, subtitle: String, thumbnails: List<Thumbnail>, round: Boolean = false, width: Dp = 148.dp, onLongClick: (() -> Unit)? = null, onClick: () -> Unit) {
    Column(
        Modifier.width(width).clip(RoundedCornerShape(8.dp)).combinedClickable(onClick = onClick, onLongClick = onLongClick).padding(bottom = Space.xs),
    ) {
        Artwork(
            thumbnails,
            width,
            shape = if (round) CircleShape else RoundedCornerShape(8.dp),
            fallback = if (round) Icons.Rounded.Person else Icons.Rounded.Album,
        )
        Spacer(Modifier.height(Space.s))
        Text(
            title,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            textAlign = if (round) TextAlign.Center else TextAlign.Start,
            modifier = Modifier.fillMaxWidth(),
        )
        if (subtitle.isNotEmpty()) {
            Text(
                subtitle,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = Palette.muted,
                style = MaterialTheme.typography.bodySmall,
                textAlign = if (round) TextAlign.Center else TextAlign.Start,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
fun ItemCard(item: Item, siblings: List<Track> = emptyList()) {
    val nav = LocalNavigator.current
    when (item) {
        is Item.Song -> {
            var menu by remember { mutableStateOf(false) }
            Box {
                Card(item.track.title, item.track.artistLine, item.track.thumbnails, onLongClick = { menu = true }) {
                    val index = siblings.indexOfFirst { it.id == item.track.id }
                    if (index >= 0) Play.tracks(siblings, index) else Play.radio(item.track)
                }
                TrackMenu(item.track, menu, { menu = false }, nav)
            }
        }
        is Item.Album -> Card(item.album.name, item.album.subtitle, item.album.thumbnails) { nav.go(Screen.Album(item.album.id)) }
        is Item.Artist -> Card(item.artist.name, item.artist.subscribers ?: "Artist", item.artist.thumbnails, round = true) { nav.go(Screen.Artist(item.artist.id)) }
        is Item.Playlist -> Card(item.playlist.name, item.playlist.author ?: "Playlist", item.playlist.thumbnails) { nav.go(Screen.Playlist(item.playlist.id)) }
    }
}

fun albumItems(albums: List<AlbumSummary>) = albums.map { Item.Album(it) }
fun artistItems(artists: List<ArtistSummary>) = artists.map { Item.Artist(it) }
fun playlistItems(playlists: List<PlaylistSummary>) = playlists.map { Item.Playlist(it) }

/** A titled shelf of cards that scrolls sideways. */
fun LazyListScope.shelf(title: String, items: List<Item>) {
    if (items.isEmpty()) return
    item(key = "shelf-title-$title") { SectionTitle(title) }
    item(key = "shelf-$title") {
        val tracks = items.filterIsInstance<Item.Song>().map { it.track }
        LazyRow(contentPadding = PaddingValues(horizontal = Space.l), horizontalArrangement = Arrangement.spacedBy(Space.m)) {
            items(items) { ItemCard(it, tracks) }
        }
    }
}

fun LazyListScope.shelves(shelves: List<Shelf>) {
    shelves.forEachIndexed { index, shelf -> shelf(shelf.title.ifEmpty { "More" } + if (index > 0 && shelves.take(index).any { it.title == shelf.title }) " " + index else "", shelf.items) }
}

/** Waits a moment after the last change of `value`, then gives it: for search suggestions. */
@Composable
fun <T> debounced(value: T, millis: Long = 250): State<T> {
    val out = remember { mutableStateOf(value) }
    LaunchedEffect(value) {
        kotlinx.coroutines.delay(millis)
        out.value = value
    }
    return out
}
