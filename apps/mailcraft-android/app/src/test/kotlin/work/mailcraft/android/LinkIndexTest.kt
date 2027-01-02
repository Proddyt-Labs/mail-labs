// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.mailcraft_mobile.BlockKindView
import uniffi.mailcraft_mobile.BlockView

/** Which links of a message can be followed (#3259): at most 2,000, and the sender's before any other. */
class LinkIndexTest {
    private fun sender(n: Int) = B.span("link", link = "https://lumen.example/$n")

    private fun found(n: Int) = B.span("address", link = "https://example.org/$n").copy(found = true)

    private fun index(vararg blocks: BlockView) =
        linkIndex(blocks.toList()) { LinkInfo(LinkGoes.Browser, it) }.keys

    @Test
    fun foundLinksTakeOnlyTheRoomTheSendersLeave() {
        val text = (0 until 1_000).map(::found) + (0 until 1_500).map(::sender)
        val kept = index(
            B.block(BlockKindView.Paragraph, *text.toTypedArray()),
            B.image("cid:last", "last", link = "https://lumen.example/last"),
        )
        assertEquals(2_000, kept.size)
        assertTrue("https://lumen.example/1499" in kept && "https://lumen.example/last" in kept)
        assertEquals(499, kept.count { it.startsWith("https://example.org/") })
    }

    @Test
    fun aFoundLinkIsFollowedLikeAnyOther() {
        assertEquals(setOf("https://example.org/1"), index(B.block(BlockKindView.Paragraph, found(1))))
    }
}
