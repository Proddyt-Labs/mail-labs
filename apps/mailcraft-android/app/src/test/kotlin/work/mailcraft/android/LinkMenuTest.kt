// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val WRITTEN = "https://shop.example/?id=7&utm_source=letter"
private const val CLEAN = "https://shop.example/?id=7"

class LinkMenuTest {
    private val cleaned = LinkInfo(LinkGoes.Browser, CLEAN, WRITTEN)
    private val plain = LinkInfo(LinkGoes.Browser, CLEAN)

    @Test
    fun aLinkWithCodesTakenOffOffersItsOriginal() {
        val every = listOf(LinkChoice.Open, LinkChoice.CopyLink, LinkChoice.OpenOriginal, LinkChoice.CopyOriginal)
        assertEquals(every, linkChoices(cleaned))
        assertEquals(listOf(LinkChoice.Open, LinkChoice.CopyLink), linkChoices(plain))
        assertEquals(LinkInfo(LinkGoes.Browser, WRITTEN), cleaned.asWritten())
        assertEquals(plain, plain.asWritten())
    }

    @Test
    fun withTheSwitchOffEveryLinkOpensAsWritten() {
        val links = mapOf(WRITTEN to cleaned)
        assertEquals(links, linksFor(links, removeCodes = true))
        assertEquals(mapOf(WRITTEN to LinkInfo(LinkGoes.Browser, WRITTEN)), linksFor(links, removeCodes = false))
    }

    @Test
    fun theSwitchStartsOnAndIsKept() {
        assertTrue(readingPrefsFrom { _, default -> default }.removeTrackingCodes)
        val off = readingPrefsFrom { key, default -> if (key == "remove_tracking_codes") false else default }
        assertFalse(off.removeTrackingCodes)
    }

    @Test
    fun aScreenReaderIsOfferedTheOriginalToo() {
        val labels = linkActionLabels(EnglishTexts, listOf(LinkRange(0, 1, cleaned)))
        val expected = listOf(
            "Open link: $CLEAN",
            "Copy Link: $CLEAN",
            "Open Original Link: $WRITTEN",
            "Copy Original Link: $WRITTEN",
        )
        assertEquals(expected, labels)
    }

    // Compose throws on the 32nd custom action of one node: the app would close with a screen reader on.
    @Test
    fun aTextWithManyLinksStaysUnderTheLimitAndLeavesNoneOut() {
        for (coded in listOf(true, false)) {
            val links = (1..40).map { n ->
                val written = "https://x$n.example/?utm_source=a".takeIf { coded }
                LinkRange(n, n + 1, LinkInfo(LinkGoes.Browser, "https://x$n.example/", written))
            }
            val offered = linkActions(links)
            assertEquals(30, offered.actions.size)
            assertTrue(offered.actions.all { it.first == LinkChoice.Open })
            assertTrue(offered.more)
            assertEquals(31, linkActionLabels(EnglishTexts, links).size)
            assertEquals("Links", linkActionLabels(EnglishTexts, links).last())
            assertEquals(links.map { it.link }, linkList(links))
        }
    }

    @Test
    fun originalsGoFirstWhenThereIsNoRoomForThem() {
        val links = (1..11).map { n ->
            LinkRange(n, n + 1, LinkInfo(LinkGoes.Browser, "https://x$n.example/", "https://x$n.example/?utm_source=a"))
        }
        val offered = linkActions(links)
        assertEquals(30, offered.actions.size)
        assertEquals(11, offered.actions.count { it.first == LinkChoice.Open })
        assertTrue(offered.more)
    }

    @Test
    fun aLinkWithoutCodesCanBeCopiedToo() {
        val labels = linkActionLabels(EnglishTexts, listOf(LinkRange(0, 1, plain), LinkRange(2, 3, cleaned)))
        val expected = listOf(
            "Open link: $CLEAN",
            "Copy Link: $CLEAN",
            "Open Original Link: $WRITTEN",
            "Copy Original Link: $WRITTEN",
        )
        assertEquals(expected, labels)
        assertEquals(expected.take(2), linkActionLabels(EnglishTexts, listOf(LinkRange(0, 1, plain))))
    }

    @Test
    fun whatFitsIsOfferedAsItIs() {
        val links = (1..16).map { LinkRange(it, it + 1, LinkInfo(LinkGoes.Browser, "https://x$it.example/")) }
        assertEquals(30, linkActions(links.take(15)).actions.size)
        assertFalse(linkActions(links.take(15)).more)
        assertEquals(30, linkActions(links).actions.size)
        assertTrue(linkActions(links).more)
    }
}
