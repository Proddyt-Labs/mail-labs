// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import android.view.MotionEvent
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** When a question that another app raised takes a yes. */
class OutsideQuestionTest {
    private val guard = OutsideYes()
    private var yes = 0

    private fun tap(flags: Int = 0) {
        guard.touched(down = true, flags)
        guard.touched(down = false, flags)
        guard.answer { yes += 1 }
    }

    private fun focus(on: Boolean): CompletableDeferred<Unit> {
        val moment = CompletableDeferred<Unit>()
        looking = CoroutineScope(Dispatchers.Unconfined).launch { guard.focused(on) { moment.await() } }
        return moment
    }

    private var looking: kotlinx.coroutines.Job? = null

    @Test
    fun aTapIsAYesOnlyOnceTheQuestionWasSeenForAMoment() {
        tap()
        assertEquals("before it has the focus", 0, yes)
        val moment = focus(true)
        tap()
        assertEquals("as it comes up under a finger", 0, yes)
        moment.complete(Unit)
        assertTrue(guard.seen)
        tap()
        assertEquals(1, yes)
    }

    @Test
    fun losingTheFocusStartsTheMomentAgain() {
        focus(true).complete(Unit)
        focus(false)
        assertFalse(guard.seen)
        tap()
        val again = focus(true)
        tap()
        assertEquals(0, yes)
        // The focus goes before the moment is over: it is never over.
        looking?.cancel()
        again.complete(Unit)
        tap()
        assertEquals(0, yes)
    }

    @Test
    fun aTouchThroughOrUnderAnotherAppsWindowIsNoYes() {
        focus(true).complete(Unit)
        for (flag in listOf(MotionEvent.FLAG_WINDOW_IS_OBSCURED, MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED)) {
            tap(flag)
            assertEquals(0, yes)
            assertTrue("and the owner is told why", guard.covered)
            // Covered only as the finger went down, or only as it came up.
            guard.touched(down = true, flag)
            guard.touched(down = false, 0)
            guard.answer { yes += 1 }
            guard.touched(down = true, 0)
            guard.touched(down = false, flag)
            guard.answer { yes += 1 }
            assertEquals(0, yes)
        }
        tap()
        assertEquals("once nothing covers it", 1, yes)
    }

    @Test
    fun whatIsWrittenLiftsTheMomentAloneAndOnlyWhenAYesWouldCount() {
        guard.written()
        val moment = focus(true)
        guard.written()
        tap()
        assertEquals("written before the moment was over", 0, yes)
        moment.complete(Unit)
        guard.touched(down = true, MotionEvent.FLAG_WINDOW_IS_OBSCURED)
        guard.written()
        guard.touched(down = true, 0)
        focus(false)
        tap()
        assertEquals("written under another app's window", 0, yes)
        focus(true).complete(Unit)
        guard.written()
        focus(false)
        tap()
        assertEquals("theirs: no moment to wait for again", 1, yes)
        tap(MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED)
        assertEquals("but never a covered touch", 1, yes)
    }

    @Test
    fun aScreenReadersFingerCoversAndClearsAsATouchDoes() {
        focus(true).complete(Unit)
        for (flag in listOf(MotionEvent.FLAG_WINDOW_IS_OBSCURED, MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED)) {
            guard.saw(MotionEvent.ACTION_HOVER_ENTER, flag)
            assertTrue(guard.covered)
            guard.saw(MotionEvent.ACTION_HOVER_MOVE, 0)
            guard.saw(MotionEvent.ACTION_HOVER_EXIT, 0)
            assertTrue("to the end of it", guard.covered)
            guard.saw(MotionEvent.ACTION_HOVER_ENTER, 0)
            assertFalse("the other window was closed", guard.covered)
            guard.saw(MotionEvent.ACTION_HOVER_MOVE, flag)
            assertTrue("covered on the way", guard.covered)
            guard.saw(MotionEvent.ACTION_DOWN, 0)
            assertFalse(guard.covered)
        }
    }

    /** The question of a file from another app is made in one place, which has the guard. */
    @Test
    fun theImportIsAskedThroughTheOneGuardedQuestion() {
        val sources = File("src/main/kotlin").walkTopDown().filter { it.extension == "kt" }.associate { it.name to it.readText() }
        val editor = sources.getValue("CalendarEditor.kt")
        assertTrue("is Ask.Import -> return ImportQuestion(" in editor)
        assertTrue("OutsideQuestion(" in editor.substringAfter("private fun ImportQuestion(").substringBefore("\n}\n"))
        // The composer and its menu, a window of its own, each tell the guard of the focus and of every touch.
        val composer = sources.getValue("ComposerScreen.kt")
        for (told in listOf("WatchFocus(guard)", "odifier.watched(guard)")) assertEquals(told, 2, composer.split(told).size - 1)
        // Nothing else says yes for the owner, and nothing else takes the file in.
        assertEquals(setOf("CalendarController.kt"), sources.filterValues { "importCalendarFile(" in it }.keys)
    }
}
