package eat.prune.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Explore
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.LibraryMusic
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eat.prune.android.App

/** A page of the app. Its key keeps its scroll and its loaded data when going back to it. */
sealed interface Screen {
    val key: String

    data object Home : Screen { override val key = "home" }
    data object Explore : Screen { override val key = "explore" }
    data object Search : Screen { override val key = "search" }
    data object Library : Screen { override val key = "library" }
    data class Album(val id: String) : Screen { override val key = "album/$id" }
    data class Artist(val id: String) : Screen { override val key = "artist/$id" }
    data class Playlist(val id: String) : Screen { override val key = "playlist/$id" }
    data class Mood(val id: String, val name: String) : Screen { override val key = "mood/$id" }
    data object Settings : Screen { override val key = "settings" }
    data object About : Screen { override val key = "about" }
    data object SignIn : Screen { override val key = "sign-in" }
}

/** The pages open in the tab, the tab's page at the bottom. */
class Navigator {
    val stack = mutableStateListOf<Screen>(Screen.Home)
    var nowPlaying by mutableStateOf(false)
    /** Whether Now Playing shows the lyrics instead of the art; it stays so the next time it opens. */
    var lyrics by mutableStateOf(false)
    val current: Screen get() = stack.last()
    val tab: Screen get() = stack.first()

    fun go(screen: Screen) {
        nowPlaying = false
        if (current != screen) stack.add(screen)
    }

    fun back(): Boolean {
        if (nowPlaying) {
            nowPlaying = false
            return true
        }
        if (stack.size <= 1) return false
        stack.removeAt(stack.lastIndex)
        return true
    }

    fun tab(screen: Screen) {
        nowPlaying = false
        if (stack.size == 1 && stack[0] == screen) return
        stack.clear()
        stack.add(screen)
    }
}

val LocalNavigator = staticCompositionLocalOf { Navigator() }

private data class Tab(val screen: Screen, val label: String, val icon: ImageVector)

private val tabs = listOf(
    Tab(Screen.Home, "Home", Icons.Rounded.Home),
    Tab(Screen.Explore, "Explore", Icons.Rounded.Explore),
    Tab(Screen.Search, "Search", Icons.Rounded.Search),
    Tab(Screen.Library, "Library", Icons.Rounded.LibraryMusic),
)

@Composable
fun Root() {
    val nav = remember { Navigator() }
    val core = App.core
    val state by core.state.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val pages = rememberSaveableStateHolder()
    val scope = rememberCoroutineScope()
    val sheet = remember { NowPlayingSheet(scope) }
    val release: (Float) -> Unit = { nav.nowPlaying = sheet.release(it) }
    LaunchedEffect(nav.nowPlaying) { sheet.settle(nav.nowPlaying) }
    LaunchedEffect(Unit) {
        runCatching { core.refreshAccount() }
        core.toasts.collect { snackbar.showSnackbar(it) }
    }
    BackHandler(enabled = nav.nowPlaying || nav.stack.size > 1) { nav.back() }
    CompositionLocalProvider(LocalNavigator provides nav) {
        val density = LocalDensity.current
        var height by remember { mutableIntStateOf(0) }
        var tabsHeight by remember { mutableIntStateOf(0) }
        val bar = with(density) { MINI_PLAYER_HEIGHT.toPx() }
        sheet.height = (height - tabsHeight - bar).coerceAtLeast(0f)
        Box(Modifier.fillMaxSize().background(Palette.background).onSizeChanged { height = it.height }) {
            val below = with(density) { tabsHeight.toDp() } + if (state.track != null) MINI_PLAYER_HEIGHT else 0.dp
            Box(Modifier.fillMaxSize().statusBarsPadding().padding(bottom = below)) {
                val screen = nav.current
                pages.SaveableStateProvider(screen.key) { Page(screen) }
            }
            if (state.track != null && sheet.height > 0f) PlayerPanel(state, sheet, open = { nav.nowPlaying = true }, close = { nav.nowPlaying = false }, release = release)
            // The tabs slide away as Now Playing opens.
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .onSizeChanged { tabsHeight = it.height }
                    .graphicsLayer { translationY = (1f - sheet.closed) * size.height },
            ) {
                NavigationBar(containerColor = Palette.raised, tonalElevation = 0.dp, windowInsets = WindowInsets.navigationBars) {
                    tabs.forEach { tab ->
                        NavigationBarItem(
                            selected = nav.tab == tab.screen,
                            onClick = { nav.tab(tab.screen) },
                            icon = { Icon(tab.icon, null) },
                            label = { Text(tab.label) },
                            colors = NavigationBarItemDefaults.colors(
                                selectedIconColor = Palette.onAccent,
                                indicatorColor = LocalAccent.current,
                                selectedTextColor = LocalAccent.current,
                                unselectedIconColor = Palette.muted,
                                unselectedTextColor = Palette.muted,
                            ),
                        )
                    }
                }
            }
            SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter).windowInsetsPadding(WindowInsets.navigationBars).padding(bottom = 140.dp))
        }
    }
}

@Composable
private fun Page(screen: Screen) {
    when (screen) {
        Screen.Home -> HomeScreen()
        Screen.Explore -> ExploreScreen()
        Screen.Search -> SearchScreen()
        Screen.Library -> LibraryScreen()
        is Screen.Album -> AlbumScreen(screen.id)
        is Screen.Artist -> ArtistScreen(screen.id)
        is Screen.Playlist -> PlaylistScreen(screen.id)
        is Screen.Mood -> MoodScreen(screen.id, screen.name)
        Screen.Settings -> SettingsScreen()
        Screen.About -> AboutScreen()
        Screen.SignIn -> SignInScreen()
    }
}
