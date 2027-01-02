// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Every way another app has of starting a message goes through the guard on Send and Discard. */
class ComposeHostTest {
    /**
     * (In a snapshot that is dropped: the host keeps Compose state, and a write to it with no window to
     * take it in leaves every screenshot after it in this process waiting for its second frame.)
     */
    private fun sentAtOnce(begin: (ComposeHost) -> Unit): Boolean {
        val apart = Snapshot.takeMutableSnapshot()
        return try {
            apart.enter { begunAndSent(begin) }
        } finally {
            apart.dispose()
        }
    }

    private fun begunAndSent(begin: (ComposeHost) -> Unit): Boolean {
        val source = FakeCompose(composeView(text = "Hello", to = listOf(Cast.ada)))
        val host = ComposeHost(source, EnglishTexts, CoroutineScope(Dispatchers.Unconfined), Dispatchers.Unconfined)
        begin(host)
        assertEquals(1, source.calls.count { it.startsWith("start") })
        host.actions().onDiscard()
        host.actions().onSend()
        return source.calls.any { it.startsWith("send") || it.startsWith("close") }
    }

    private val unreadable = object : ShareReader {
        override fun read(uri: String, cap: Int) = ShareRead.Unreadable
    }

    @Test
    fun whatAnotherAppStartedWaitsAndWhatTheOwnerBeganDoesNot() {
        val asked = listOf(
            Incoming.Mailto("mailto:ada@example.org?body=Hello"),
            Incoming.Reply(3uL),
            Incoming.Share("Hello", "https://example.org/", emptyList()),
            Incoming.Share(null, null, listOf("content://example/1")),
        )
        for (incoming in asked) {
            assertFalse(sentAtOnce { assertTrue(it.beginIncoming(incoming, unreadable, "work.mailcraft.files")) })
        }
        assertTrue(sentAtOnce { it.newMessage() })
    }
}
