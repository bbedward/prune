package eat.prune.android.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LyricsTimingTest {
    private fun line(start: Double, text: String, words: List<LyricWord> = emptyList(), end: Double = 0.0, background: Boolean = false) =
        LyricLine(start, end, text, words, "", background, 0)

    private val lines = listOf(
        line(1.0, "Hello there", listOf(LyricWord(1.0, 1.5, "Hello "), LyricWord(1.5, 2.5, "there"))),
        line(3.0, "(there)", background = true),
        line(3.0, "Second line"),
        line(20.0, "After a break"),
    )

    @Test
    fun breaksFillLongGaps() {
        val rows = LyricsTiming.rows(lines)
        assertEquals(5, rows.size)
        val gap = rows[3] as LyricRow.Break
        // An untimed line is held at most 8 s, so a long silence after it shows as a break.
        assertEquals(11.0, gap.start, 0.0)
        assertEquals(20.0, gap.end, 0.0)
    }

    @Test
    fun centresTheLastLeadLineThatStarted() {
        val rows = LyricsTiming.rows(lines)
        assertEquals(-1, LyricsTiming.centred(rows, 0.5))
        assertEquals(0, LyricsTiming.centred(rows, 1.2))
        assertEquals(2, LyricsTiming.centred(rows, 3.5))
        assertEquals(4, LyricsTiming.centred(rows, 21.0))
    }

    @Test
    fun wordsFillAsTheyAreSung() {
        val first = lines[0]
        assertEquals(0.0, LyricsTiming.sung(first, 2.5, 0.5), 1e-9)
        assertEquals(3.0, LyricsTiming.sung(first, 2.5, 1.25), 1e-9)
        assertEquals(6.0 + 2.5, LyricsTiming.sung(first, 2.5, 2.0), 1e-9)
        assertEquals(11.0, LyricsTiming.sung(first, 2.5, 3.0), 1e-9)
        val row = LyricsTiming.rows(lines)[0]
        assertTrue(LyricsTiming.lit(row, 2.8))
        assertFalse(LyricsTiming.lit(row, 3.1))
    }
}
