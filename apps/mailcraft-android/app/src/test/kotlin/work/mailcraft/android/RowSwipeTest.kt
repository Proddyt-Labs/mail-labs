// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import kotlin.math.cos
import kotlin.math.sin
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The two decisions of a row's swipe; [RowSwipeGestureTest] drives them with touches. */
class RowSwipeTest {
    private fun sideways(degrees: Double): Boolean =
        isSideways((100 * cos(Math.toRadians(degrees))).toFloat(), (100 * sin(Math.toRadians(degrees))).toFloat())

    @Test
    fun aSwipeIsWithinTwentyFiveDegreesOfLevel() {
        for (degrees in listOf(0.0, 24.0, -24.0, 156.0, 180.0, 204.0)) assertTrue("$degrees", sideways(degrees))
        for (degrees in listOf(26.0, -26.0, 45.0, 90.0, 154.0, 270.0)) assertFalse("$degrees", sideways(degrees))
    }

    @Test
    fun onlyAFairPartOfTheWidthActsHoweverFast() {
        assertTrue(swipeCommits(300f, 1000f, 0f, 300f))
        assertTrue(swipeCommits(-300f, 1000f, 0f, 300f))
        assertFalse(swipeCommits(299f, 1000f, 5000f, 300f))
        assertFalse(swipeCommits(-299f, 1000f, -5000f, 300f))
        assertFalse(swipeCommits(0f, 0f, 0f, 300f))
    }

    @Test
    fun flickingBackCallsItOff() {
        assertFalse(swipeCommits(500f, 1000f, -400f, 300f))
        assertFalse(swipeCommits(-500f, 1000f, 400f, 300f))
        assertTrue(swipeCommits(500f, 1000f, -200f, 300f))
    }
}
