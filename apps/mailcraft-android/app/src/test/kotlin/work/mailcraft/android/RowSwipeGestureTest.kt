// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:OptIn(ExperimentalMaterial3Api::class, InternalComposeUiApi::class)

package work.mailcraft.android

import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.LayoutDirection
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import app.cash.paparazzi.SnapshotHandler
import java.lang.reflect.Proxy
import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/**
 * Frames are drawn only to run the clock; no picture is kept or compared. A proxy, because the handler is
 * given `java.awt` pictures, which an Android module's tests cannot name.
 */
private fun <T> ignoring(type: Class<T>, answer: () -> Any? = { null }): T =
    checkNotNull(type.cast(Proxy.newProxyInstance(type.classLoader, arrayOf(type)) { _, method, _ ->
        if (method.name == "newFrameHandler") answer() else null
    }))

private val NoPictures: SnapshotHandler =
    ignoring(SnapshotHandler::class.java) { ignoring(SnapshotHandler.FrameHandler::class.java) }

/** Where the finger is, frame by frame. The last point is where it lifts. */
private fun path(dx: Float, dy: Float, frames: Int): List<Pair<Float, Float>> =
    (1..frames).map { dx * it / frames to dy * it / frames }

private class Seen {
    val done = ArrayList<Triage>()
    var opened = 0
    var menus = 0
    var refreshes = 0
    var shiftMax = 0f
    var shiftAtEnd = 0f
    var scrolled = false
    var finished = false
}

/**
 * Real touch events on a pulled, scrolling list of [SwipeableRow]s, one a frame. Pixel 5: 1080 px wide,
 * so 30 % of a row is 324 px, and the system's touch slop is about 22 px.
 */
class RowSwipeGestureTest {
    @get:Rule
    val paparazzi = Paparazzi(deviceConfig = DeviceConfig.PIXEL_5, snapshotHandler = NoPictures)

    /** Puts the finger down on the row of [sender] (so far down the list that it can scroll back) and moves it. */
    @Suppress("LongMethod", "LongParameterList")
    private fun touch(
        moves: List<Pair<Float, Float>>,
        rtl: Boolean = false,
        sender: String = "Sender 3",
        fromItem: Int = 0,
        holdFrames: Int = 0,
        restFrames: Int = 0,
    ): Seen {
        val seen = Seen()
        val view = ComposeView(paparazzi.context)
        view.setContent {
            val host = LocalView.current
            val list = LazyListState(fromItem)
            val direction = if (rtl) LayoutDirection.Rtl else LayoutDirection.Ltr
            CompositionLocalProvider(LocalLayoutDirection provides direction) {
                ShellShots.Fixed {
                    PullToRefreshBox(isRefreshing = false, onRefresh = { seen.refreshes++ }) {
                        LazyColumn(state = list) {
                            items(40) { i ->
                                SwipeableRow(
                                    EnglishTexts, FakeMailSource.row(i + 1), SwipeConfig(),
                                    RowActions({ seen.done += it }, { seen.menus++ }, { seen.opened++ }),
                                )
                            }
                        }
                    }
                }
            }
            LaunchedEffect(Unit) {
                repeat(SETTLE) { withFrameNanos {} }
                val (x0, top) = checkNotNull(at(host, sender))
                val y0 = top + INTO_ROW
                var time = 1_000L
                fun send(action: Int, x: Float, y: Float) {
                    val event = MotionEvent.obtain(1_000L, time, action, x, y, 0)
                    event.source = InputDevice.SOURCE_TOUCHSCREEN
                    host.dispatchTouchEvent(event)
                    event.recycle()
                }
                fun watch() {
                    val x = at(host, sender)?.first ?: return
                    seen.shiftAtEnd = x - x0
                    if (abs(x - x0) > abs(seen.shiftMax)) seen.shiftMax = x - x0
                }
                val startX = host.width / 2f
                send(MotionEvent.ACTION_DOWN, startX, y0)
                repeat(holdFrames) { withFrameNanos {}; time += FRAME_MS }
                var last = 0f to 0f
                for (move in moves) {
                    withFrameNanos {}
                    time += FRAME_MS
                    send(MotionEvent.ACTION_MOVE, startX + move.first, y0 + move.second)
                    last = move
                    watch()
                }
                withFrameNanos {}
                watch()
                // The finger rests where it is, with no events, before it lifts.
                repeat(restFrames) { withFrameNanos {}; time += FRAME_MS }
                time += FRAME_MS
                send(MotionEvent.ACTION_UP, startX + last.first, y0 + last.second)
                repeat(AFTER) { withFrameNanos {}; watch() }
                seen.scrolled = list.firstVisibleItemIndex != fromItem || list.firstVisibleItemScrollOffset != 0
                seen.finished = true
            }
        }
        paparazzi.gif(view, end = GIF_MS, fps = FPS)
        assertTrue("the gesture ran to its end", seen.finished)
        return seen
    }

    /** The place of the sender's words, which move with the row. */
    private fun at(view: View, sender: String): Pair<Float, Float>? {
        fun find(n: SemanticsNode): SemanticsNode? {
            if (n.config.getOrNull(SemanticsProperties.Text)?.any { it.text == sender } == true) return n
            return n.children.firstNotNullOfOrNull(::find)
        }
        val root = (view as? RootForTest)?.semanticsOwner?.unmergedRootSemanticsNode ?: return null
        return find(root)?.positionInRoot?.let { it.x to it.y }
    }

    private fun assertLeftAlone(seen: Seen) {
        assertEquals("actions done", emptyList<Triage>(), seen.done)
        assertEquals("the row moved", 0f, seen.shiftMax, 1f)
    }

    // A drag that is more down or up than clearly sideways is the list's.

    @Test
    fun aSlantedPullRefreshes() {
        val seen = touch(path(360f, 600f, 30))
        assertLeftAlone(seen)
        assertEquals(1, seen.refreshes)
    }

    @Test
    fun aSlantedPullInFewLargeStepsLeavesTheRow() = assertLeftAlone(touch(path(180f, 300f, 3)))

    @Test
    fun aSlantedScrollScrolls() {
        val seen = touch(path(-300f, -500f, 25), sender = "Sender 8", fromItem = 4)
        assertLeftAlone(seen)
        assertTrue("the list scrolled", seen.scrolled)
    }

    @Test
    fun aSlantedFlickInOneStepLeavesTheRow() =
        assertLeftAlone(touch(listOf(-90f to -130f, -180f to -260f), sender = "Sender 8", fromItem = 4))

    @Test
    fun aPauseInAScrollDoesNotHandItToTheRow() {
        val part = path(-150f, -200f, 12)
        val more = part + List(4) { part.last() } + path(-150f, -200f, 12).map { it.first - 150f to it.second - 200f }
        assertLeftAlone(touch(more, sender = "Sender 8", fromItem = 4))
    }

    @Test
    fun thirtyDegreesFromLevelIsStillTheList() = assertLeftAlone(touch(path(346f, 200f, 20)))

    // A row's swipe: far enough, and it acts once.

    @Test
    fun aLongDragToTheRightArchivesOnce() {
        val seen = touch(path(450f, 0f, 20))
        assertEquals(listOf(Triage.Archive), seen.done)
        assertEquals(0f, seen.shiftAtEnd, 1f)
        assertEquals(false, seen.scrolled)
    }

    @Test
    fun aLongDragToTheLeftDeletesOnce() = assertEquals(listOf(Triage.Delete), touch(path(-450f, 0f, 20)).done)

    @Test
    fun twentyDegreesFromLevelStillSwipes() = assertEquals(listOf(Triage.Archive), touch(path(450f, 160f, 20)).done)

    @Test
    fun inARightToLeftLanguageTheSidesSwap() {
        assertEquals(listOf(Triage.Archive), touch(path(-450f, 0f, 20), rtl = true).done)
    }

    @Test
    fun inARightToLeftLanguageTheOtherSideDeletes() {
        assertEquals(listOf(Triage.Delete), touch(path(450f, 0f, 20), rtl = true).done)
    }

    @Test
    fun aShortDragSpringsBack() {
        val seen = touch(path(250f, 0f, 30))
        assertEquals(emptyList<Triage>(), seen.done)
        assertTrue("it followed the finger", seen.shiftMax > 150f)
        assertEquals(0f, seen.shiftAtEnd, 1f)
    }

    @Test
    fun aShortQuickFlickDoesNothing() {
        val seen = touch(path(-150f, 0f, 3))
        assertEquals(emptyList<Triage>(), seen.done)
        assertEquals(0f, seen.shiftAtEnd, 1f)
    }

    @Test
    fun flickedBackBeforeLettingGoDoesNothing() {
        val seen = touch(path(600f, 0f, 20) + listOf(520f to 0f, 440f to 0f))
        assertEquals(emptyList<Triage>(), seen.done)
        assertEquals(0f, seen.shiftAtEnd, 1f)
    }

    @Test
    fun movedBackThenHeldStillBeforeLettingGoStillActs() {
        val seen = touch(path(600f, 0f, 20) + listOf(520f to 0f, 440f to 0f), restFrames = 20)
        assertEquals(listOf(Triage.Archive), seen.done)
    }

    // The rest of the row stays as it was.

    @Test
    fun aTapStillOpens() {
        val seen = touch(emptyList())
        assertEquals(1, seen.opened)
        assertLeftAlone(seen)
    }

    @Test
    fun aTapThatWigglesStillOpens() = assertEquals(1, touch(listOf(8f to 6f, 12f to 8f)).opened)

    @Test
    fun aLongPressStillAsksForTheMenu() {
        val seen = touch(emptyList(), holdFrames = 60)
        assertEquals(1, seen.menus)
        assertEquals(0, seen.opened)
    }

    private companion object {
        const val FPS = 60
        const val FRAME_MS = 16L
        const val SETTLE = 5
        const val AFTER = 60
        const val INTO_ROW = 40f
        const val GIF_MS = 2_600L
    }
}
