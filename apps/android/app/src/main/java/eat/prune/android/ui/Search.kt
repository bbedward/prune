package eat.prune.android.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.NorthWest
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import eat.prune.android.App
import eat.prune.android.core.Item
import eat.prune.android.core.QueueSource

@Composable
fun SearchScreen() {
    var query by rememberSaveable { mutableStateOf("") }
    var submitted by rememberSaveable { mutableStateOf("") }
    var editing by rememberSaveable { mutableStateOf(true) }
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val requester = remember { FocusRequester() }
    val search = { text: String ->
        query = text
        submitted = text.trim()
        editing = false
        keyboard?.hide()
        focus.clearFocus()
    }
    LaunchedEffect(Unit) { if (submitted.isEmpty()) runCatching { requester.requestFocus() } }
    Column(Modifier.fillMaxSize()) {
        TextField(
            value = query,
            onValueChange = {
                query = it
                editing = true
            },
            placeholder = { Text("Songs, albums, artists, playlists") },
            leadingIcon = { Icon(Icons.Rounded.Search, null) },
            trailingIcon = {
                if (query.isNotEmpty()) IconButton(onClick = {
                    query = ""
                    editing = true
                    runCatching { requester.requestFocus() }
                }) { Icon(Icons.Rounded.Close, "Clear") }
            },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { if (query.isNotBlank()) search(query) }),
            shape = RoundedCornerShape(28.dp),
            colors = TextFieldDefaults.colors(
                focusedContainerColor = Palette.raisedHigh,
                unfocusedContainerColor = Palette.raisedHigh,
                focusedIndicatorColor = androidx.compose.ui.graphics.Color.Transparent,
                unfocusedIndicatorColor = androidx.compose.ui.graphics.Color.Transparent,
                cursorColor = Palette.foreground,
            ),
            modifier = Modifier.fillMaxWidth().padding(horizontal = Space.l, vertical = Space.s).focusRequester(requester),
        )
        if (editing || submitted.isEmpty()) {
            Suggestions(query, search)
        } else {
            Results(submitted, refresh) { refresh++ }
        }
    }
}

@Composable
private fun Suggestions(query: String, pick: (String) -> Unit) {
    val typed by debounced(query.trim(), 200)
    val suggestions by produceState(emptyList<String>(), typed) {
        value = if (typed.isEmpty()) emptyList() else runCatching { App.core.suggestions(typed) }.getOrDefault(value)
    }
    LazyColumn(Modifier.fillMaxSize()) {
        items(suggestions, key = { it }) { text ->
            Row(
                Modifier.fillMaxWidth().clickable { pick(text) }.padding(horizontal = Space.l, vertical = Space.m),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Rounded.Search, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(Space.l))
                Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                Icon(Icons.Rounded.NorthWest, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun Results(query: String, refresh: Int, retry: () -> Unit) {
    val results by rememberLoad("search/$query", refresh) { App.core.search(query) }
    Page(results, retry) { found ->
        if (found.isEmpty) {
            Centered { Text("Nothing found for “$query”.", color = Palette.muted) }
            return@Page
        }
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
            found.correctedQuery?.let { corrected ->
                item(key = "corrected") { EmptyLine("Showing results for “$corrected”") }
            }
            found.top?.let { top ->
                item(key = "top-title") { SectionTitle("Top result") }
                item(key = "top") {
                    when (top) {
                        is Item.Song -> TrackRow(top.track, onPlay = { Play.radio(top.track) })
                        else -> Row(Modifier.padding(horizontal = Space.l)) { ItemCard(top) }
                    }
                }
            }
            if (found.tracks.isNotEmpty()) {
                item(key = "songs") { SectionTitle("Songs") }
                itemsIndexed(found.tracks, key = { i, t -> "song-$i-${t.id}" }) { index, track ->
                    TrackRow(track, onPlay = { Play.tracks(found.tracks, index, QueueSource.search(query)) })
                }
            }
            shelf("Albums", albumItems(found.albums))
            shelf("Artists", artistItems(found.artists))
            shelf("Playlists", playlistItems(found.playlists))
            if (found.videos.isNotEmpty()) {
                item(key = "videos") { SectionTitle("Videos") }
                itemsIndexed(found.videos, key = { i, t -> "video-$i-${t.id}" }) { index, track ->
                    TrackRow(track, onPlay = { Play.tracks(found.videos, index, QueueSource.search(query)) })
                }
            }
        }
    }
}
