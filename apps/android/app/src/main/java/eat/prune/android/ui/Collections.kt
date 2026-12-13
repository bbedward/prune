package eat.prune.android.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Radio
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eat.prune.android.App
import eat.prune.android.core.Playlist
import eat.prune.android.core.QueueSource
import eat.prune.android.core.Thumbnail
import eat.prune.android.core.Track

/** The top of an album, playlist or artist: big art, its name, a line under it and Play and Shuffle. */
@Composable
private fun Header(
    thumbnails: List<Thumbnail>,
    title: String,
    subtitle: String,
    description: String?,
    round: Boolean = false,
    tracks: List<Track>,
    play: (Int) -> Unit,
    shuffle: () -> Unit,
    third: Pair<ImageVector, () -> Unit>? = null,
) {
    Column(Modifier.fillMaxWidth().padding(horizontal = Space.l), horizontalAlignment = Alignment.CenterHorizontally) {
        Artwork(thumbnails, 220.dp, shape = if (round) CircleShape else androidx.compose.foundation.shape.RoundedCornerShape(10.dp), fallback = if (round) Icons.Rounded.Person else Icons.Rounded.PlayArrow)
        Text(
            title,
            style = MaterialTheme.typography.headlineSmall,
            textAlign = TextAlign.Center,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = Space.l),
        )
        if (subtitle.isNotEmpty()) {
            Text(subtitle, color = Palette.muted, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = Space.xs))
        }
        if (!description.isNullOrBlank()) {
            var open by remember { mutableStateOf(false) }
            Text(
                description,
                color = Palette.muted,
                style = MaterialTheme.typography.bodySmall,
                textAlign = TextAlign.Center,
                maxLines = if (open) Int.MAX_VALUE else 3,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = Space.s).clickable(interactionSource = null, indication = null) { open = !open },
            )
        }
        if (tracks.isNotEmpty()) {
            Row(Modifier.padding(top = Space.l, bottom = Space.s), horizontalArrangement = Arrangement.spacedBy(Space.m)) {
                Button(onClick = { play(0) }, colors = ButtonDefaults.buttonColors(containerColor = LocalAccent.current, contentColor = Palette.onAccent)) {
                    Icon(Icons.Rounded.PlayArrow, null)
                    Text("Play", modifier = Modifier.padding(start = Space.xs))
                }
                OutlinedButton(onClick = shuffle) {
                    Icon(Icons.Rounded.Shuffle, null, modifier = Modifier.size(20.dp))
                    Text("Shuffle", modifier = Modifier.padding(start = Space.xs))
                }
                third?.let { (icon, action) ->
                    OutlinedButton(onClick = action) { Icon(icon, "Radio", modifier = Modifier.size(20.dp)) }
                }
            }
        }
    }
}

private fun shuffled(tracks: List<Track>, source: QueueSource) {
    if (tracks.isEmpty()) return
    App.core.player(eat.prune.android.core.PlayerCommand.setShuffle(true))
    Play.tracks(tracks, tracks.indices.random(), source)
}

@Composable
private fun playingId(): String? = App.core.state.collectAsStateWithLifecycle().value.track?.id

@Composable
fun AlbumScreen(id: String) {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val album by rememberLoad("album/$id", refresh) { App.core.album(id) }
    val nav = LocalNavigator.current
    val playing = playingId()
    Column(Modifier.fillMaxSize()) {
        TopBar("", onBack = { nav.back() })
        Page(album, { refresh++ }) { a ->
            val source = QueueSource.album(a.summary.id.ifEmpty { id })
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                item(key = "header") {
                    Header(
                        a.summary.thumbnails,
                        a.summary.name,
                        a.summary.subtitle,
                        a.description,
                        tracks = a.tracks,
                        play = { Play.tracks(a.tracks, it, source) },
                        shuffle = { shuffled(a.tracks, source) },
                    )
                }
                itemsIndexed(a.tracks, key = { i, t -> "$i-${t.id}" }) { index, track ->
                    TrackRow(track, onPlay = { Play.tracks(a.tracks, index, source) }, number = index + 1, showArt = false, playing = track.id == playing)
                }
                val artist = a.summary.artists.firstOrNull { it.id != null }
                if (artist != null) {
                    item(key = "artist") {
                        Box(Modifier.fillMaxWidth().padding(Space.l), contentAlignment = Alignment.Center) {
                            OutlinedButton(onClick = { nav.go(Screen.Artist(artist.id!!)) }) { Text("More from ${artist.name}") }
                        }
                    }
                }
            }
        }
    }
}

/** The most tracks of a playlist the page loads. */
private const val PLAYLIST_LIMIT = 500

/** The playlist's tracks: its first page at once, then the rest as it comes in. */
@Composable
private fun rememberAllTracks(playlist: Playlist): List<Track> {
    val tracks by produceState(playlist.tracks, playlist) {
        var next = playlist.continuation
        while (next != null && value.size < PLAYLIST_LIMIT) {
            val page = runCatching { App.core.playlistMore(next) }.getOrNull() ?: break
            if (page.tracks.isEmpty()) break
            value = (value + page.tracks).take(PLAYLIST_LIMIT)
            next = page.continuation
        }
    }
    return tracks
}

@Composable
fun PlaylistScreen(id: String) {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val playlist by rememberLoad("playlist/$id", refresh) { App.core.playlist(id) }
    val nav = LocalNavigator.current
    val playing = playingId()
    Column(Modifier.fillMaxSize()) {
        TopBar("", onBack = { nav.back() })
        Page(playlist, { refresh++ }) { p ->
            val source = QueueSource.playlist(p.summary.id.ifEmpty { id })
            val tracks = rememberAllTracks(p)
            val line = listOfNotNull(p.summary.author, (p.summary.trackCount ?: tracks.size.toLong()).let { "$it songs" }).joinToString(" • ")
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                item(key = "header") {
                    Header(
                        p.summary.thumbnails,
                        p.summary.name,
                        line,
                        p.description,
                        tracks = tracks,
                        play = { Play.tracks(tracks, it, source) },
                        shuffle = { shuffled(tracks, source) },
                    )
                }
                itemsIndexed(tracks, key = { i, t -> "$i-${t.id}" }) { index, track ->
                    TrackRow(track, onPlay = { Play.tracks(tracks, index, source) }, playing = track.id == playing)
                }
            }
        }
    }
}

@Composable
fun ArtistScreen(id: String) {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val artist by rememberLoad("artist/$id", refresh) { App.core.artist(id) }
    val nav = LocalNavigator.current
    val playing = playingId()
    Column(Modifier.fillMaxSize()) {
        TopBar("", onBack = { nav.back() })
        Page(artist, { refresh++ }) { a ->
            val source = QueueSource.artist(a.summary.id.ifEmpty { id })
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                item(key = "header") {
                    Header(
                        a.summary.thumbnails,
                        a.summary.name,
                        a.summary.subscribers ?: "",
                        a.description,
                        round = true,
                        tracks = a.topTracks,
                        play = { Play.tracks(a.topTracks, it, source) },
                        shuffle = { shuffled(a.topTracks, source) },
                        third = a.topTracks.firstOrNull()?.let { first -> Icons.Rounded.Radio to { Play.radio(first) } },
                    )
                }
                if (a.topTracks.isNotEmpty()) {
                    item(key = "top") { SectionTitle("Songs") }
                    itemsIndexed(a.topTracks, key = { i, t -> "top-$i-${t.id}" }) { index, track ->
                        TrackRow(track, onPlay = { Play.tracks(a.topTracks, index, source) }, playing = track.id == playing)
                    }
                }
                shelf("Albums", albumItems(a.albums))
                shelf("Singles and EPs", albumItems(a.singles))
                shelf("Fans might also like", artistItems(a.related))
            }
        }
    }
}
