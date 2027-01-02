// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.animation.core.animate
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.input.pointer.util.addPointerInputChange
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sign
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** How steep a drag may be and still be a row's swipe: the tangent of 25 degrees. */
private const val MAX_SLOPE = 0.466f

/** How far a finger goes, in touch slops, before a swipe is told from a scroll (the list takes its own at one). */
private const val DECIDE_SLOPS = 2f

/** How much of its width a row has to be dragged for its action to be done. */
private const val COMMIT_FRACTION = 0.3f

/** A row flicked back faster than this as it is let go does nothing. */
private val FlickBack = 125.dp

/** Whether a movement is clearly sideways, and so a row's and not the list's. */
internal fun isSideways(dx: Float, dy: Float): Boolean = abs(dy) <= abs(dx) * MAX_SLOPE

/** Whether a row let go [offset] from its place, moving at [velocity], does its action: speed never does it. */
internal fun swipeCommits(offset: Float, width: Float, velocity: Float, flickBack: Float): Boolean =
    width > 0f && abs(offset) >= width * COMMIT_FRACTION && velocity * sign(offset) > -flickBack

/**
 * [content] that a sideways drag moves, with [backdrop] behind it; let go far enough, it slides out, [onSwiped]
 * is called and it is back in its place (the list changes when the core has done what was asked). `toEnd` is a
 * swipe in the reading direction.
 *
 * Not Material's SwipeToDismissBox: that takes a drag once its sideways part passes the touch slop, however far
 * it also went down, and it is asked before the list and the pull to refresh; and it acts on any quick flick.
 */
@Composable
@Suppress("LongMethod")
internal fun RowSwipeBox(
    onSwiped: (toEnd: Boolean) -> Unit,
    backdrop: @Composable (toEnd: Boolean) -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val rtl by rememberUpdatedState(LocalLayoutDirection.current == LayoutDirection.Rtl)
    val swiped by rememberUpdatedState(onSwiped)
    val scope = rememberCoroutineScope()
    // Where the row is, in pixels to the right of its place.
    var offset by remember { mutableFloatStateOf(0f) }
    val side by remember { derivedStateOf { sign(offset) } }
    Box(
        modifier.pointerInput(Unit) {
            var settling: Job? = null
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                // One action at a time: a row on its way out or back is not caught again.
                val start = if (settling?.isActive == true) null else awaitSideways(down)
                if (start != null) {
                    val tracker = VelocityTracker()
                    tracker.addPointerInputChange(down)
                    tracker.addPointerInputChange(start)
                    val moved = start.position.x - down.position.x
                    offset = moved - sign(moved) * viewConfiguration.touchSlop
                    val letGo = drag(start.id) {
                        offset += it.positionChange().x
                        tracker.addPointerInputChange(it)
                        it.consume()
                    }
                    // The release too: after a rest it clears the speed of the movement before it.
                    currentEvent.changes.firstOrNull { it.changedToUpIgnoreConsumed() }
                        ?.let { tracker.addPointerInputChange(it) }
                    val width = size.width.toFloat()
                    val acts = letGo &&
                        swipeCommits(offset, width, tracker.calculateVelocity().x, FlickBack.toPx())
                    val to = if (acts) sign(offset) * width else 0f
                    settling = scope.launch {
                        animate(offset, to) { value, _ -> offset = value }
                        if (acts) {
                            swiped((to > 0f) != rtl)
                            offset = 0f
                        }
                    }
                }
            }
        },
        propagateMinConstraints = true,
    ) {
        if (side != 0f) {
            Box(Modifier.matchParentSize()) { backdrop((side > 0f) != rtl) }
        }
        Box(Modifier.absoluteOffset { IntOffset(offset.roundToInt(), 0) }) { content() }
    }
}

/**
 * The movement that makes [down] a swipe, consumed so that the list and the row's tap let go; null when it is
 * not one. The angle is asked once, so a drag that began as a scroll is never taken up later.
 */
private suspend fun AwaitPointerEventScope.awaitSideways(down: PointerInputChange): PointerInputChange? {
    val far = viewConfiguration.touchSlop * DECIDE_SLOPS
    var change = awaitHeld(down)
    while (change != null && (change.position - down.position).getDistance() < far) {
        // The list is asked after the row: see whether it took this movement.
        awaitPointerEvent(PointerEventPass.Final)
        change = if (change.isConsumed) null else awaitHeld(down)
    }
    val swipe = change?.takeIf { isSideways(it.position.x - down.position.x, it.position.y - down.position.y) }
    swipe?.consume()
    return swipe
}

/** [down]'s finger in the next event, while it is on the screen and nothing else has taken its movement. */
private suspend fun AwaitPointerEventScope.awaitHeld(down: PointerInputChange): PointerInputChange? =
    awaitPointerEvent().changes.firstOrNull { it.id == down.id && it.pressed && !it.isConsumed }
