// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MagicNumber", "MaxLineLength", "LongParameterList")

package work.mailcraft.android

import java.io.ByteArrayInputStream
import java.time.DayOfWeek
import java.time.LocalDate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CalendarMappingTest {
    @Test
    fun aRuleTheEditorCanShowIsShownAndOneItCannotIsKept() {
        val weekly = repeatOf(RuleFacts("weekly", 2u, listOf("mon", "wed"), null, 6u, null))
        assertEquals(RepeatDraft(Repeat.Weekly, 2, setOf(DayOfWeek.MONDAY, DayOfWeek.WEDNESDAY), RepeatEnd.After(6)), weekly)
        val until = repeatOf(RuleFacts("daily", 1u, emptyList(), null, null, "2026-12-31"))
        assertEquals(RepeatEnd.On(LocalDate.parse("2026-12-31")), until.end)
        assertFalse(until.kept)
        // The second Tuesday of the month, a rule with a day it can't name, an interval beyond reach, both ends.
        assertTrue(repeatOf(RuleFacts("monthly", 1u, listOf("tue"), 2, null, null)).kept)
        assertTrue(repeatOf(RuleFacts("weekly", 1u, listOf("xyz"), null, null, null)).kept)
        assertTrue(repeatOf(RuleFacts("daily", 1u, listOf("mon"), null, null, null)).kept)
        assertTrue(repeatOf(RuleFacts("weekly", 500u, emptyList(), null, null, null)).kept)
        assertTrue(repeatOf(RuleFacts("weekly", 1u, emptyList(), null, 3u, "2026-12-31")).kept)
        assertTrue(repeatOf(RuleFacts("fortnightly", 1u, emptyList(), null, null, null)).kept)
        assertTrue(repeatOf(RuleFacts("daily", 1u, emptyList(), null, null, "not a day")).kept)
    }

    @Test
    fun repeatsAndRemindersAreSaidInWords() {
        assertEquals("Every week", describeRepeat("weekly", 1u, EnglishTexts))
        assertEquals("Every 3 months", describeRepeat("monthly", 3u, EnglishTexts))
        assertEquals("Every day", describeRepeat("daily", 0u, EnglishTexts))
        assertEquals("", describeRepeat("nonsense", 1u, EnglishTexts))
        assertEquals("No reminder", reminderLabel(null, EnglishTexts))
        assertEquals("At the time of the event", reminderLabel(0, EnglishTexts))
        assertEquals("15 minutes before", reminderLabel(15, EnglishTexts))
        assertEquals("1 hour before", reminderLabel(60, EnglishTexts))
        assertEquals("2 days before", reminderLabel(2880, EnglishTexts))
        assertEquals("1 week before", reminderLabel(10080, EnglishTexts))
        assertEquals("90 minutes before", reminderLabel(90, EnglishTexts))
        assertTrue(reminderChoices.all { reminderLabel(it, EnglishTexts).isNotBlank() })
    }

    @Test
    fun whatAnImportDidIsSaidInWords() {
        assertEquals("1 event added to the calendar.", importedNote(1, 0, EnglishTexts))
        assertEquals("3 events added to the calendar.", importedNote(3, 0, EnglishTexts))
        assertEquals("3 events added to the calendar, and the tasks in the file.", importedNote(3, 2, EnglishTexts))
        assertEquals("2 tasks", importedNote(0, 2, EnglishTexts))
        assertEquals("The file holds no events.", importedNote(0, 0, EnglishTexts))
    }

    @Test
    fun theQuestionSaysHowManyEventsAndTasks() {
        assertEquals("1 event · 2 tasks", importCounts(IcsLook.Holds("a.ics", 1, 2), EnglishTexts))
        assertEquals("3 events", importCounts(IcsLook.Holds("a.ics", 3, 0), EnglishTexts))
        assertEquals("1 task", importCounts(IcsLook.Holds("a.ics", 0, 1), EnglishTexts))
        assertNull(importReplaces(IcsLook.Holds("a.ics", 3, 0), EnglishTexts))
        assertEquals("It replaces 2 events that are in your calendar now.", importReplaces(IcsLook.Holds("a.ics", 3, 0, 2), EnglishTexts))
    }

    @Test
    fun calendarTypesAreKnownAndFilesAreReadToTheirCapOnly() {
        assertTrue(isCalendarType("text/calendar"))
        assertTrue(isCalendarType("Text/Calendar; charset=utf-8"))
        assertTrue(isCalendarType("application/ics"))
        assertFalse(isCalendarType("text/plain"))
        assertFalse(isCalendarType(null))
        assertEquals(3, readCapped(ByteArrayInputStream(ByteArray(3)), 3)?.size)
        assertNull(readCapped(ByteArrayInputStream(ByteArray(4)), 3))
        assertEquals(0, readCapped(ByteArrayInputStream(ByteArray(0)), 3)?.size)
        assertNull(readCapped(ByteArrayInputStream(ByteArray(ICS_MAX_BYTES + 1)), ICS_MAX_BYTES))
    }

    @Test
    fun aCountTheEditorCannotHoldIsKeptAndNotCut() {
        // 2,000 times would be cut to the editor's 999 by a save that changed only the title.
        assertTrue(repeatOf(RuleFacts("daily", 1u, emptyList(), null, 2000u, null)).kept)
        assertTrue(repeatOf(RuleFacts("daily", 1u, emptyList(), null, 0u, null)).kept)
        val most = repeatOf(RuleFacts("daily", 1u, emptyList(), null, RepeatDraft.MAX_COUNT.toUInt(), null))
        assertFalse(most.kept)
        assertEquals(RepeatEnd.After(RepeatDraft.MAX_COUNT), most.end)
    }
}
