// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** How an unread row differs from a read one (#3400): by colour as well as weight, and every ink is readable. */
class MailRowLookTest {
    private val unread = InboxRow(1u, "Ada", "Subject", "Preview", true, 1_730_000_000)
    private val read = unread.copy(unread = false)
    private val schemes = mapOf("light" to LightColors, "dark" to DarkColors)

    private fun contrast(a: Color, b: Color): Double {
        val (hi, lo) = listOf(a.luminance(), b.luminance()).sortedDescending()
        return (hi + 0.05) / (lo + 0.05)
    }

    private fun ColorScheme.fills(row: InboxRow) = listOf(rowFill(row, this), rowFill(row.copy(flagged = true), this))

    @Test
    fun everyInkMeetsFourAndAHalfToOneOnItsFillInLightAndDark() {
        for ((name, colors) in schemes) {
            for (row in listOf(unread, read)) {
                for (fill in colors.fills(row)) {
                    assertTrue("$name sender ${row.unread}", contrast(rowInk(row, colors), fill) >= 4.5)
                    assertTrue("$name time ${row.unread}", contrast(rowTimeInk(row, colors), fill) >= 4.5)
                    assertTrue("$name preview", contrast(colors.onSurfaceVariant, fill) >= 4.5)
                }
            }
        }
    }

    @Test
    fun unreadAndReadDifferInInkAndTheAccentIsTheTimes() {
        for (colors in schemes.values) {
            assertNotEquals(rowInk(unread, colors), rowInk(read, colors))
            assertEquals(colors.primary, rowTimeInk(unread, colors))
            assertNotEquals(colors.primary, rowTimeInk(read, colors))
        }
    }

    @Test
    fun aFlaggedRowKeepsItsTintWhetherReadOrNot() {
        for (colors in schemes.values) {
            assertEquals(colors.surface, rowFill(unread, colors))
            assertNotEquals(colors.surface, rowFill(unread.copy(flagged = true), colors))
            assertEquals(rowFill(unread.copy(flagged = true), colors), rowFill(read.copy(flagged = true), colors))
        }
    }

    @Test
    fun theScreenReaderSaysUnreadOnceAndNothingForRead() {
        assertEquals("Unread", rowDescription(EnglishTexts, unread))
        assertEquals("", rowDescription(EnglishTexts, read))
        assertEquals("Unread, Flagged", rowDescription(EnglishTexts, unread.copy(flagged = true)))
    }
}
