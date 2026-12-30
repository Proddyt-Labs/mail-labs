// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.mailcraft_mobile.SpanView

/** Superscript and subscript (#3214): how far Compose is told to shift them. */
class RaisedTextTest {
    /** How many sp each span is shifted up: Compose counts in the ascent of the paragraph's text. */
    private fun shifts(base: Int, vararg spans: SpanView): List<Float> =
        styled(spans.toList(), Paper(0xFFFFFF, 0, 0), emptyMap(), base).text.spanStyles.map {
            (it.item.baselineShift?.multiplier ?: 0f) * base * ASCENT
        }

    @Test
    fun aSuperscriptIsRaisedByAThirdOfTheTextBesideIt() {
        val (line, up, low) = shifts(
            BASE_SIZE,
            B.span("5"),
            B.span("th", size = 10u).copy(rise = 33),
            B.span("2", size = 10u).copy(rise = -20),
        )
        assertEquals(0f, line)
        assertEquals(0.33f * BASE_SIZE, up, 0.01f)
        assertEquals(-0.20f * BASE_SIZE, low, 0.01f)
        // In a heading, and in a line whose text has a size of its own.
        assertEquals(0.33f * 26, shifts(26, B.span("5"), B.span("th", size = 14u).copy(rise = 33))[1], 0.01f)
        assertEquals(0.33f * 30, shifts(BASE_SIZE, B.span("5", size = 30u), B.span("th").copy(rise = 33))[1], 0.01f)
        // With none before it, the text after it.
        assertEquals(0.33f * 30, shifts(BASE_SIZE, B.span("1").copy(rise = 33), B.span("x", size = 30u))[0], 0.01f)
    }

    @Test
    fun aLargerTextInASuperscriptIsRaisedAsTheRestOfIt() {
        val up = shifts(
            BASE_SIZE,
            B.span("x"),
            B.span("a").copy(rise = 33),
            B.span("b", size = 40u).copy(rise = 33),
            B.span("c").copy(rise = 33),
        )
        assertEquals(listOf(up[1], up[1], up[1]), up.drop(1))
    }

    /** A line break may be at the end of the large text, or inside any span. */
    @Test
    fun aSuperscriptIsRaisedByTheTextOfItsOwnLine() {
        val after = shifts(BASE_SIZE, B.span("A\n", size = 48u), B.span("2").copy(rise = 33), B.span("x"))
        assertEquals(0.33f * BASE_SIZE, after[1], 0.01f)
        val broken = shifts(BASE_SIZE, B.span("A", size = 48u), B.span("1\n2").copy(rise = 33), B.span("x"))
        assertEquals(0.33f * 48, broken[1], 0.01f)
        assertEquals(0.33f * BASE_SIZE, broken[2], 0.01f)
    }
}
