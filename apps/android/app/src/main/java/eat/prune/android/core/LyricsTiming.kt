package eat.prune.android.core

/** A row of the lyrics view: a line, or an instrumental break between lines. */
sealed interface LyricRow {
    val start: Double
    val end: Double

    data class Line(val index: Int, val line: LyricLine, override val start: Double, override val end: Double) : LyricRow
    data class Break(override val start: Double, override val end: Double) : LyricRow
}

/** Where the words are at a moment: which rows to light, which to centre, how far the sweep is. */
object LyricsTiming {
    /** A gap of more than this many seconds between lines shows an instrumental break. */
    const val BREAK_GAP = 5.0
    /** Seconds a line keeps its highlight after the next starts. */
    const val LINGER = 0.5
    /** The longest an untimed line is held before the next starts. */
    const val HOLD = 8.0

    /** The lines with their ends filled in (the next lead line's start when unknown, at most [HOLD] on), and breaks in the gaps. */
    fun rows(lines: List<LyricLine>): List<LyricRow> {
        val rows = mutableListOf<LyricRow>()
        var lastEnd = 0.0
        lines.forEachIndexed { index, line ->
            val next = lines.drop(index + 1).firstOrNull { !it.background && it.start > line.start }
            val end = when {
                line.end > line.start -> line.end
                line.words.isNotEmpty() && line.words.last().end > line.start -> line.words.last().end
                next != null -> minOf(next.start, line.start + HOLD)
                else -> line.start + HOLD
            }
            if (!line.background && line.start - lastEnd > BREAK_GAP) rows.add(LyricRow.Break(lastEnd, line.start))
            rows.add(LyricRow.Line(index, line, line.start, end))
            if (!line.background) lastEnd = maxOf(lastEnd, end)
        }
        return rows
    }

    /** The row to centre at `t`: the break playing, else the last lead line that started. -1 before the first. */
    fun centred(rows: List<LyricRow>, t: Double): Int {
        var found = -1
        rows.forEachIndexed { index, row ->
            if (row.start > t) return found
            when (row) {
                is LyricRow.Break -> if (t < row.end) found = index
                is LyricRow.Line -> if (!row.line.background) found = index
            }
        }
        return found
    }

    /** Whether a row is lit at `t`: started and not yet past its end and linger. */
    fun lit(row: LyricRow, t: Double): Boolean = t >= row.start && t < row.end + LINGER

    /** Seconds the sweep is averaged over, so it glides through short syllables (the desktop's `SWEEP_WINDOW`). */
    const val SWEEP_WINDOW = 0.24

    /** [sung] averaged over [SWEEP_WINDOW] with triangular weights, as the desktop's sweep. */
    fun swept(line: LyricLine, end: Double, t: Double): Double {
        val taps = 7
        var total = 0.0
        var weights = 0.0
        for (i in 0 until taps) {
            val weight = minOf(i + 1, taps - i).toDouble()
            total += weight * sung(line, end, t + SWEEP_WINDOW * (i.toDouble() / (taps - 1) - 0.5))
            weights += weight
        }
        return total / weights
    }

    /** How many characters of the line are sung at `t`, fractional within a word. */
    fun sung(line: LyricLine, end: Double, t: Double): Double {
        if (line.words.isEmpty()) return if (t >= line.start) line.text.length.toDouble() else 0.0
        var characters = 0.0
        line.words.forEachIndexed { index, word ->
            val wordEnd = when {
                word.end > word.start -> word.end
                index + 1 < line.words.size -> line.words[index + 1].start
                else -> end
            }
            if (t < word.start) return characters
            if (t >= wordEnd) {
                characters += word.text.length
                return@forEachIndexed
            }
            return characters + word.text.length * ((t - word.start) / (wordEnd - word.start).coerceAtLeast(0.001))
        }
        return characters
    }
}
