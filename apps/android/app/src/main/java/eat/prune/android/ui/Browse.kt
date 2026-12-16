package eat.prune.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eat.prune.android.App
import eat.prune.android.core.Feed
import eat.prune.android.core.Item
import eat.prune.android.core.Shelf
import eat.prune.android.core.Mood

/** The account's picture, or Settings' gear: both open Settings. */
@Composable
fun AccountButton() {
    val nav = LocalNavigator.current
    val account by App.core.account.collectAsStateWithLifecycle()
    IconButton(onClick = { nav.go(Screen.Settings) }) {
        val avatar = account?.avatarUrl
        if (avatar != null) Artwork(avatar, Modifier.size(30.dp), CircleShape, Icons.Rounded.Person)
        else Icon(Icons.Rounded.Settings, "Settings")
    }
}

/** The most pages of shelves Home loads, as a bound on a feed that never ends. */
private const val HOME_PAGES = 10

/** Home's first page at once, then the pages after it as they come in. */
@Composable
private fun rememberAllShelves(feed: Feed): List<Shelf> {
    val shelves by produceState(feed.shelves, feed) {
        var next = feed.continuation
        repeat(HOME_PAGES) {
            val token = next ?: return@produceState
            val page = runCatching { App.core.homeMore(token) }.getOrNull() ?: return@produceState
            value = value + page.shelves
            next = page.continuation
        }
    }
    return shelves
}

@Composable
fun HomeScreen() {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val home by rememberLoad("home", refresh) { App.core.home() }
    Column(Modifier.fillMaxSize()) {
        TopBar("Home") {
            IconButton(onClick = { refresh++ }) { Icon(Icons.Rounded.Refresh, "Refresh") }
            AccountButton()
        }
        Page(home, { refresh++ }) { feed ->
            val shelves = rememberAllShelves(feed)
            if (shelves.isEmpty()) {
                Centered { Text("Nothing here yet.", color = Palette.muted) }
                return@Page
            }
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                shelves(shelves)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ExploreScreen() {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val explore by rememberLoad("explore", refresh) { App.core.explore() }
    val nav = LocalNavigator.current
    Column(Modifier.fillMaxSize()) {
        TopBar("Explore") { AccountButton() }
        Page(explore, { refresh++ }) { page ->
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                shelf("New albums and singles", albumItems(page.newAlbums))
                shelves(page.charts)
                shelf("New music videos", page.newVideos.map { Item.Song(it) })
                listOf("Moods and moments" to page.moods, "Genres" to page.genres).forEach { (title, moods) ->
                    if (moods.isEmpty()) return@forEach
                    item(key = "moods-$title") {
                        Column {
                            SectionTitle(title)
                            FlowRow(
                                Modifier.padding(horizontal = Space.l),
                                horizontalArrangement = Arrangement.spacedBy(Space.s),
                                verticalArrangement = Arrangement.spacedBy(Space.s),
                            ) {
                                moods.forEach { mood -> MoodChip(mood) { nav.go(Screen.Mood(mood.id, mood.name)) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MoodChip(mood: Mood, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(8.dp)).background(Palette.raisedHigh).clickable(onClick = onClick).height(40.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(4.dp).fillMaxSize().background(Color(mood.color.toInt()).copy(alpha = 1f)))
        Text(mood.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, modifier = Modifier.padding(horizontal = Space.m))
    }
}

@Composable
fun MoodScreen(id: String, name: String) {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val mood by rememberLoad("mood/$id", refresh) { App.core.mood(id) }
    val nav = LocalNavigator.current
    Column(Modifier.fillMaxSize()) {
        TopBar(name, onBack = { nav.back() })
        Page(mood, { refresh++ }) { shelves ->
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) { shelves(shelves) }
        }
    }
}

@Composable
fun LibraryScreen() {
    var refresh by rememberSaveable { mutableIntStateOf(0) }
    val account by App.core.account.collectAsStateWithLifecycle()
    val library by rememberLoad("library/${account?.name}", refresh) { App.core.library() }
    val nav = LocalNavigator.current
    Column(Modifier.fillMaxSize()) {
        TopBar("Library") {
            IconButton(onClick = { refresh++ }) { Icon(Icons.Rounded.Refresh, "Refresh") }
            AccountButton()
        }
        Page(library, { refresh++ }) { lib ->
            if (!lib.signedIn) {
                Centered {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(Space.m)) {
                        Text("Your library", style = MaterialTheme.typography.headlineSmall)
                        Text("Sign in to YouTube Music to see your playlists, albums, artists and liked songs.", color = Palette.muted, textAlign = androidx.compose.ui.text.style.TextAlign.Center)
                        Spacer(Modifier.height(Space.s))
                        androidx.compose.material3.Button(onClick = { nav.go(Screen.SignIn) }) { Text("Sign in") }
                    }
                }
                return@Page
            }
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = Space.xl)) {
                shelf("Playlists", playlistItems(lib.playlists))
                shelf("Albums", albumItems(lib.albums))
                shelf("Artists", artistItems(lib.artists))
                if (lib.liked.isNotEmpty()) {
                    item(key = "liked") { SectionTitle("Liked songs") }
                    itemsIndexed(lib.liked.take(50), key = { i, t -> "liked-$i-${t.id}" }) { index, track ->
                        TrackRow(track, onPlay = { Play.tracks(lib.liked, index, eat.prune.android.core.QueueSource.playlist("LM")) })
                    }
                }
                if (lib.history.isNotEmpty()) {
                    item(key = "history") { SectionTitle("Recently played") }
                    itemsIndexed(lib.history.take(30), key = { i, t -> "history-$i-${t.id}" }) { _, track ->
                        TrackRow(track, onPlay = { Play.radio(track) })
                    }
                }
            }
        }
    }
}

@Composable
fun EmptyLine(text: String) {
    Text(text, color = Palette.muted, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.fillMaxWidth().padding(Space.l))
}
