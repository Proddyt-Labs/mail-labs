// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import org.junit.Assert.assertEquals
import org.junit.Test

/** The app's windows when the data on the phone goes: none of before is left, in Recents neither. */
class AppWindowsTest {
    /** A phone with windows named by their task's number and a letter, as `7a`. */
    private class Phone(vararg tasks: Pair<Int, Boolean>) : WindowSystem<String> {
        val tasks = tasks.toMap().toMutableMap()
        val log = ArrayList<String>()

        override fun taskOf(window: String) = window.dropLast(1).toInt()

        override fun end(window: String) {
            log += "end $window"
            tasks -= taskOf(window)
        }

        override fun tasks() = tasks.map { (id, running) ->
            OldTask(id, running) {
                log += "end task $id"
                tasks -= id
            }
        }

        override fun replace(front: String) {
            log += "replace $front"
        }
    }

    private val removedPage = NavState().openPage(SettingsPage.RemoveData)

    @Test
    fun startingOverEndsAllButTheTaskInFrontWhichStartsAnew() {
        val phone = Phone(7 to true, 8 to true, 9 to false)
        val windows = AppWindows(phone)
        listOf("7a", "8a", "6a").forEach(windows::created)
        windows.destroyed("6a")
        assertEquals(NavState(), windows.startAt())
        windows.startOver("7a")
        assertEquals(listOf("end 8a", "end task 9", "replace 7a"), phone.log)
        assertEquals(setOf(7), phone.tasks.keys)
        // The new window says what was done, once.
        assertEquals(removedPage, windows.startAt())
        assertEquals(NavState(), windows.startAt())
    }

    @Test
    fun withNoneInFrontEveryOneEndsAndTheNextStartSaysSo() {
        val phone = Phone(7 to true, 9 to false)
        val windows = AppWindows(phone)
        windows.created("7a")
        windows.startOver(null)
        assertEquals(listOf("end 7a", "end task 9"), phone.log)
        assertEquals(removedPage, windows.startAt())
    }

    @Test
    fun atAStartOnlyTheWindowsOfBeforeEnd() {
        val phone = Phone(7 to true, 8 to false, 9 to false)
        val windows = AppWindows(phone)
        windows.finishing()
        windows.created("8a")
        windows.endOld()
        assertEquals(listOf("end task 9"), phone.log)
        assertEquals(removedPage, windows.startAt())
    }
}
