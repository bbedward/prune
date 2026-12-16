package eat.prune.android.core

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// The core's model (crates/prune-core/src/model.rs and prune-ytm's pages), read from its JSON.

data class Thumbnail(val url: String, val width: Int)

/** The smallest thumbnail at least `size` wide, resized to a square of `size` as YouTube Music serves them. */
fun List<Thumbnail>.art(size: Int): String? {
    val best = filter { it.width >= size }.minByOrNull { it.width } ?: maxByOrNull { it.width } ?: return null
    return sizedArt(best.url, size)
}

private val VIDEO_THUMBNAIL = Regex("""^https://i\.ytimg\.com/vi(?:_webp)?/([^/]+)/""")

/**
 * `url` as a square of `size`, when it is one of YouTube Music's resizable images. A video's thumbnail
 * can't be resized: above 480 it is the largest one YouTube keeps, which not every video has.
 */
fun sizedArt(url: String, size: Int): String {
    val video = VIDEO_THUMBNAIL.find(url)
    if (video != null) return if (size > 480) "https://i.ytimg.com/vi/${video.groupValues[1]}/maxresdefault.jpg" else url
    val at = url.lastIndexOf("=w")
    val resizable = url.contains("googleusercontent.com") || url.contains("ggpht.com")
    if (at < 0 || !resizable) return url
    return "${url.substring(0, at)}=w$size-h$size-l90-rj"
}

private fun JSON.thumbnails(): List<Thumbnail> = objects("thumbnails").map { Thumbnail(it.string("url"), it.int("width")) }

data class ArtistRef(val id: String?, val name: String)

enum class Like { Like, Dislike, Indifferent }

/** A track as the core sent it. `raw` goes back unchanged in the commands that carry tracks. */
data class Track(
    val id: String,
    val title: String,
    val artists: List<ArtistRef>,
    val albumId: String?,
    val albumName: String?,
    val duration: Double?,
    val thumbnails: List<Thumbnail>,
    val explicit: Boolean,
    val like: Like,
    val raw: JSON,
) {
    val artistLine: String get() = artists.joinToString(", ") { it.name }

    companion object {
        fun read(json: JSON) = Track(
            id = json.string("id"),
            title = json.string("title"),
            artists = json.objects("artists").map { ArtistRef(it.optionalString("id"), it.string("name")) },
            albumId = json.obj("album")?.optionalString("id"),
            albumName = json.obj("album")?.optionalString("name"),
            duration = json.optionalDouble("duration"),
            thumbnails = json.thumbnails(),
            explicit = json.bool("explicit"),
            like = runCatching { Like.valueOf(json.string("like")) }.getOrDefault(Like.Indifferent),
            raw = json,
        )
    }
}

data class AlbumSummary(val id: String, val name: String, val artists: List<ArtistRef>, val year: Int?, val thumbnails: List<Thumbnail>, val kind: String) {
    val subtitle: String get() = listOfNotNull(kind.ifEmpty { null }, artists.joinToString(", ") { it.name }.ifEmpty { null }, year?.toString()).joinToString(" • ")

    companion object {
        fun read(json: JSON) = AlbumSummary(
            id = json.string("id"),
            name = json.string("name"),
            artists = json.objects("artists").map { ArtistRef(it.optionalString("id"), it.string("name")) },
            year = json.optionalLong("year")?.toInt(),
            thumbnails = json.thumbnails(),
            kind = json.string("kind"),
        )
    }
}

data class ArtistSummary(val id: String, val name: String, val thumbnails: List<Thumbnail>, val subscribers: String?) {
    companion object {
        fun read(json: JSON) = ArtistSummary(json.string("id"), json.string("name"), json.thumbnails(), json.optionalString("subscribers"))
    }
}

data class PlaylistSummary(val id: String, val name: String, val author: String?, val trackCount: Long?, val thumbnails: List<Thumbnail>) {
    companion object {
        fun read(json: JSON) = PlaylistSummary(
            json.string("id"), json.string("name"), json.optionalString("author"), json.optionalLong("track_count"), json.thumbnails(),
        )
    }
}

/** One thing on a shelf: `{"Track": {...}}` and so on. */
sealed interface Item {
    data class Song(val track: Track) : Item
    data class Album(val album: AlbumSummary) : Item
    data class Artist(val artist: ArtistSummary) : Item
    data class Playlist(val playlist: PlaylistSummary) : Item

    companion object {
        fun read(json: JSON): Item? {
            json.obj("Track")?.let { return Song(Track.read(it)) }
            json.obj("Album")?.let { return Album(AlbumSummary.read(it)) }
            json.obj("Artist")?.let { return Artist(ArtistSummary.read(it)) }
            json.obj("Playlist")?.let { return Playlist(PlaylistSummary.read(it)) }
            return null
        }
    }
}

/** A page of shelves and the token for the next. */
data class Feed(val shelves: List<Shelf>, val continuation: String?) {
    companion object {
        fun read(json: JSON) = Feed(Shelf.list(json["shelves"] ?: kotlinx.serialization.json.JsonNull), json.optionalString("continuation"))
    }
}

data class Shelf(val title: String, val items: List<Item>) {
    companion object {
        fun read(json: JSON) = Shelf(json.string("title"), json.objects("items").mapNotNull(Item::read))
        fun list(value: kotlinx.serialization.json.JsonElement): List<Shelf> =
            (value as? JsonArray)?.mapNotNull { (it as? JsonObject)?.let(::read) }?.filter { it.items.isNotEmpty() } ?: emptyList()
    }
}

data class Album(val summary: AlbumSummary, val description: String?, val tracks: List<Track>, val playlistId: String?) {
    companion object {
        fun read(json: JSON) = Album(
            AlbumSummary.read(json.obj("summary") ?: EmptyJSON),
            json.optionalString("description"),
            json.objects("tracks").map(Track::read),
            json.optionalString("playlist_id"),
        )
    }
}

data class Artist(
    val summary: ArtistSummary,
    val description: String?,
    val topTracks: List<Track>,
    val albums: List<AlbumSummary>,
    val singles: List<AlbumSummary>,
    val related: List<ArtistSummary>,
) {
    companion object {
        fun read(json: JSON) = Artist(
            ArtistSummary.read(json.obj("summary") ?: EmptyJSON),
            json.optionalString("description"),
            json.objects("top_tracks").map(Track::read),
            json.objects("albums").map(AlbumSummary::read),
            json.objects("singles").map(AlbumSummary::read),
            json.objects("related").map(ArtistSummary::read),
        )
    }
}

/** A playlist's first tracks; `continuation` fetches more ([TrackPage]). */
data class Playlist(val summary: PlaylistSummary, val description: String?, val tracks: List<Track>, val continuation: String?) {
    companion object {
        fun read(json: JSON) = Playlist(
            PlaylistSummary.read(json.obj("summary") ?: EmptyJSON),
            json.optionalString("description"),
            json.objects("tracks").map(Track::read),
            json.optionalString("continuation"),
        )
    }
}

/** More tracks of a playlist, and the token for the page after. */
data class TrackPage(val tracks: List<Track>, val continuation: String?) {
    companion object {
        fun read(json: JSON) = TrackPage(json.objects("items").map(Track::read), json.optionalString("continuation"))
    }
}

data class SearchResults(
    val top: Item?,
    val tracks: List<Track>,
    val videos: List<Track>,
    val albums: List<AlbumSummary>,
    val artists: List<ArtistSummary>,
    val playlists: List<PlaylistSummary>,
    val correctedQuery: String?,
) {
    val isEmpty: Boolean get() = top == null && tracks.isEmpty() && videos.isEmpty() && albums.isEmpty() && artists.isEmpty() && playlists.isEmpty()

    companion object {
        fun read(json: JSON) = SearchResults(
            json.obj("top")?.let(Item::read),
            json.objects("tracks").map(Track::read),
            json.objects("videos").map(Track::read),
            json.objects("albums").map(AlbumSummary::read),
            json.objects("artists").map(ArtistSummary::read),
            json.objects("playlists").map(PlaylistSummary::read),
            json.optionalString("corrected_query"),
        )
    }
}

/** A mood or genre button of Explore, `color` as 0xAARRGGBB. */
data class Mood(val id: String, val name: String, val color: Long)

data class Explore(val charts: List<Shelf>, val newAlbums: List<AlbumSummary>, val newVideos: List<Track>, val moods: List<Mood>, val genres: List<Mood>) {
    companion object {
        private fun moods(json: JSON, key: String) = json.objects(key).map { Mood(it.string("id"), it.string("name"), it.long("color")) }

        fun read(json: JSON) = Explore(
            Shelf.list(json["charts"] ?: JsonArray(emptyList())),
            json.objects("new_albums").map(AlbumSummary::read),
            json.objects("new_videos").map(Track::read),
            moods(json, "moods"),
            moods(json, "genres"),
        )
    }
}

data class Library(
    val signedIn: Boolean,
    val playlists: List<PlaylistSummary>,
    val albums: List<AlbumSummary>,
    val artists: List<ArtistSummary>,
    val liked: List<Track>,
    val history: List<Track>,
) {
    companion object {
        fun read(json: JSON) = Library(
            json.bool("signed_in"),
            json.objects("playlists").map(PlaylistSummary::read),
            json.objects("albums").map(AlbumSummary::read),
            json.objects("artists").map(ArtistSummary::read),
            json.objects("liked").map(Track::read),
            json.objects("history").map(Track::read),
        )
    }
}

data class Account(val name: String, val handle: String?, val avatarUrl: String?) {
    companion object {
        fun read(json: JSON?) = json?.takeIf { it.isNotEmpty() }?.let { Account(it.string("name"), it.optionalString("handle"), it.optionalString("avatar_url")) }
    }
}

enum class Status { Stopped, Playing, Paused }

enum class Repeat { None, All, One }

/** The player's `state` event. The clock is a sample: see [positionAt]. */
data class PlayerState(
    val status: Status = Status.Stopped,
    val track: Track? = null,
    val position: Double = 0.0,
    val rate: Double = 0.0,
    val sampledAtMs: Long = 0,
    val duration: Double? = null,
    val volume: Double = 1.0,
    val muted: Boolean = false,
    val shuffle: Boolean = false,
    val repeat: Repeat = Repeat.None,
    val buffering: Boolean = false,
    val queue: List<Track> = emptyList(),
    val queueIndex: Int? = null,
    val canNext: Boolean = false,
    val canPrevious: Boolean = false,
    val error: String? = null,
    val artUrl: String? = null,
) {
    val playing: Boolean get() = status == Status.Playing

    /** Seconds into the track at `nowMs` (Unix milliseconds): the sample moved on at its rate, within the track. */
    fun positionAt(nowMs: Long = System.currentTimeMillis()): Double {
        val moved = position + (nowMs - sampledAtMs).coerceAtLeast(0) / 1000.0 * rate
        val end = duration ?: return moved.coerceAtLeast(0.0)
        return moved.coerceIn(0.0, end.coerceAtLeast(0.0))
    }

    companion object {
        fun read(json: JSON) = PlayerState(
            status = runCatching { Status.valueOf(json.string("status")) }.getOrDefault(Status.Stopped),
            track = json.obj("track")?.let(Track::read),
            position = json.double("position"),
            rate = json.double("rate"),
            sampledAtMs = json.long("sampled_at_ms"),
            duration = json.optionalDouble("duration"),
            volume = json.double("volume"),
            muted = json.bool("muted"),
            shuffle = json.bool("shuffle"),
            repeat = runCatching { Repeat.valueOf(json.string("repeat")) }.getOrDefault(Repeat.None),
            buffering = json.bool("buffering"),
            queue = json.objects("queue").map(Track::read),
            queueIndex = json.optionalLong("queue_index")?.toInt(),
            canNext = json.bool("can_next"),
            canPrevious = json.bool("can_previous"),
            error = json.optionalString("error"),
            artUrl = json.optionalString("art_url"),
        )
    }
}

/** `{"Album": "id"}` and so on, or "None": where a queue came from, for radio to carry on from. */
sealed interface QueueSource {
    val json: kotlinx.serialization.json.JsonElement

    data object None : QueueSource {
        override val json get() = JsonPrimitive("None")
    }

    data class Of(val kind: String, val id: String) : QueueSource {
        override val json get() = jsonOf(mapOf(kind to id))
    }

    companion object {
        fun album(id: String) = Of("Album", id)
        fun playlist(id: String) = Of("Playlist", id)
        fun artist(id: String) = Of("Artist", id)
        fun search(query: String) = Of("Search", query)
    }
}
