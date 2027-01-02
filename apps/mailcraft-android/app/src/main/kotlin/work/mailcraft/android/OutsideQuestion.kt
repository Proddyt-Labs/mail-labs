// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.view.MotionEvent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.motionEventSpy
import androidx.compose.ui.platform.LocalWindowInfo
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

/** How long a question or a message another app raised is on screen and in focus before it takes a yes. */
internal const val SEEN_MS = 1_000L

/** A touch that came through a window of another app, or while one covered part of this one. */
private const val COVERED = MotionEvent.FLAG_WINDOW_IS_OBSCURED or MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED

internal data class OutsideLook(
    /** It has been on screen and in focus for [SEEN_MS], without a break until now. */
    val seen: Boolean = false,
    /** The last touch came with another app's window over this one. */
    val covered: Boolean = false,
    /** The owner wrote in it while it took a yes: it waits for no moment any more. */
    val written: Boolean = false,
) {
    val takes get() = (seen || written) && !covered
}

/**
 * When a question that another app raised takes a yes, and a message that one started is sent or
 * discarded: once it has been [seen] for a while, so that a tap meant for what was on screen before
 * is none, and never by a touch through or under another app's window, whose words the owner may
 * have read instead of these.
 */
internal class OutsideYes {
    /** What is drawn of it. */
    val look: StateFlow<OutsideLook> get() = now
    private val now = MutableStateFlow(OutsideLook())

    /** The owner typed in it. That says it is theirs only when a yes would have been theirs too. */
    fun written() {
        now.update { if (it.takes) it.copy(written = true) else it }
    }

    val seen get() = now.value.seen
    val covered get() = now.value.covered

    /** The question came into [focus] or lost it: seen once [wait] is over (called off without it). */
    suspend fun focused(focus: Boolean, wait: suspend () -> Unit) {
        now.update { it.copy(seen = false) }
        if (!focus) return
        wait()
        now.update { it.copy(seen = true) }
    }

    /** A touch of the question, each event of it with its [flags]; one covered at any moment stays so to its end. */
    fun touched(down: Boolean, flags: Int) {
        now.update { it.copy(covered = flags and COVERED != 0 || (it.covered && !down)) }
    }

    /** An event of this window by its [action]. (A screen reader's finger is a hover: it begins as a touch does.) */
    fun saw(action: Int, flags: Int) =
        touched(down = action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_HOVER_ENTER, flags)

    val takes get() = now.value.takes

    fun answer(yes: () -> Unit) {
        if (takes) yes()
    }
}

/** Tells [guard] when this window is in focus, while it is drawn. (A dialog and a menu are windows of their own.) */
@Composable
internal fun WatchFocus(guard: OutsideYes) {
    val focus = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(guard, focus) {
        guard.focused(focus) {
            withFrameNanos {}
            delay(SEEN_MS)
        }
    }
}

/** Tells [guard] of every touch here. */
@OptIn(ExperimentalComposeUiApi::class)
internal fun Modifier.watched(guard: OutsideYes): Modifier = motionEventSpy {
    guard.saw(it.actionMasked, it.flags)
}

/**
 * The one form of a question that another app raised (a file it handed over): every such question goes through here, as
 * [OutsideYes] says when it takes a yes. A no is taken at once.
 */
@Composable
internal fun OutsideQuestion(
    texts: Texts,
    title: String,
    yes: String,
    onYes: () -> Unit,
    onNo: () -> Unit,
    guard: OutsideYes = remember { OutsideYes() },
    content: @Composable ColumnScope.() -> Unit,
) {
    AlertDialog(
        onDismissRequest = onNo,
        title = { Text(title) },
        text = {
            // (Read in here: the dialog is a window of its own, with a focus of its own.)
            WatchFocus(guard)
            val look by guard.look.collectAsState()
            Column(modifier = Modifier.watched(guard)) {
                content()
                if (look.covered) {
                    Text(
                        texts.t("Another app is showing over this question. Close it, then answer."),
                        color = MaterialTheme.colorScheme.error,
                    )
                }
                TextButton(
                    onClick = { guard.answer(onYes) },
                    enabled = look.seen,
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(yes) }
                TextButton(onClick = onNo, modifier = Modifier.fillMaxWidth()) { Text(texts.t("Cancel")) }
            }
        },
        confirmButton = {},
    )
}
