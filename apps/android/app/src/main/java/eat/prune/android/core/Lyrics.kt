package eat.prune.android.core

// prune-lyrics' result (crates/prune-lyrics/src/types.rs), as the `lyrics` event carries it.

data class LyricWord(val start: Double, val end: Double, val text: String)

data class LyricLine(
    val start: Double,
    /** 0 when unknown. */
    val end: Double,
    val text: String,
    /** Only for word-synced sources. */
    val words: List<LyricWord>,
    val voice: String,
    /** A backing vocal. */
    val background: Boolean,
    /** Shared by a lead line and its backing vocal; 0 when not grouped. */
    val group: Int,
)

data class Lyrics(
    val videoId: String,
    val found: Boolean,
    val source: String,
    val credit: String,
    val creditUrl: String,
    val synced: List<LyricLine>,
    val plain: String,
    val instrumental: Boolean,
    /** The voices in the order they first sing, for duets: the first sings on the left, the next on the right. */
    val voices: List<String>,
    val error: String?,
) {
    val wordSynced: Boolean get() = synced.any { it.words.isNotEmpty() }

    companion object {
        fun read(videoId: String, json: JSON): Lyrics {
            val lines = json.objects("synced").map { line ->
                LyricLine(
                    start = line.double("t"),
                    end = line.double("e"),
                    text = line.string("x"),
                    words = line.objects("w").map { LyricWord(it.double("t"), it.double("e"), it.string("x")) },
                    voice = line.string("voice"),
                    background = line.bool("background"),
                    group = line.int("group"),
                )
            }
            val attribution = json.obj("attribution") ?: EmptyJSON
            val name = attribution.string("name").ifEmpty { json.string("source") }
            val contributor = attribution.string("contributor")
            return Lyrics(
                videoId = videoId,
                found = json.bool("found"),
                source = json.string("source"),
                credit = attribution.string("text").ifEmpty { if (contributor.isEmpty()) name else "$name, by $contributor" },
                creditUrl = attribution.string("url"),
                synced = lines,
                plain = json.string("plain"),
                instrumental = json.bool("instrumental"),
                voices = lines.map { it.voice }.filter { it.isNotEmpty() }.distinct(),
                error = json.optionalString("error"),
            )
        }
    }
}
