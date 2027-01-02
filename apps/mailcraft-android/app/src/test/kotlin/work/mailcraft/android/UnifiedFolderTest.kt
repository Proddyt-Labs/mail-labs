// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UnifiedFolderTest {
    private val first = AccountItem(
        1uL, "Home", "home@example.org",
        listOf(
            FolderItem(10uL, null, "Inbox", "inbox", 3u),
            FolderItem(11uL, 10uL, "Nested", "inbox", 19u),
            FolderItem(12uL, null, "Sent", "sent", 0u),
        ),
    )
    private val second = AccountItem(
        2uL, "Work", "work@example.org",
        listOf(FolderItem(20uL, null, "Posteingang", "inbox", 7u)),
    )
    private val accounts = listOf(first, second)
    private val outline = MailboxOutline(accounts, 10uL)
    private val all = MailQuery(0uL, unified = UnifiedFolder.Inbox)

    @Test
    fun topLevelCountsAndAvailabilityFollowTheEngine() {
        assertEquals(10uL, UnifiedFolder.Inbox.unread(accounts))
        assertEquals(0uL, UnifiedFolder.Sent.unread(accounts))
        assertNull(UnifiedFolder.Archive.unread(accounts))
        assertNull(UnifiedFolder.Inbox.unread(listOf(first)))
        assertEquals(listOf("inbox", "drafts", "sent", "deleted", "archive"), UnifiedFolder.entries.map { it.code })
    }

    @Test
    fun defaultAndExplicitChoicesSurviveChangesToAccounts() {
        assertEquals(all, MailQuery(0uL).resolve(outline))
        assertEquals(MailQuery(20uL), MailQuery(20uL).resolve(outline))
        val single = MailboxOutline(listOf(second), 20uL)
        assertEquals(MailQuery(20uL), all.resolve(single))
        assertEquals(MailQuery(20uL), MailQuery(10uL).resolve(single))
        assertNull(all.resolve(MailboxOutline(emptyList(), null)))
        assertNull(pullAccount(accounts, 10uL, all))
        assertTrue(all.sameFolder(all.copy(filter = ListFilter.Unread)))
        assertFalse(all.sameFolder(all.copy(unified = UnifiedFolder.Sent)))
    }

    @Test
    fun savedQueriesKeepTheirScopeAndDropAccountSpecificTabs() {
        val saved = listOf(0L, 0, "primary", true, "project", false, "sent")
        val expected = MailQuery(0uL, conversations = true, search = "project", unified = UnifiedFolder.Sent)
        assertEquals(expected, MailQuery.fromSaved(saved).resolve(outline))
        assertNull(MailQuery.fromSaved(saved.dropLast(1)).unified)
        assertNull(MailQuery.fromSaved(saved.dropLast(1) + "unknown").unified)
    }

    @Test
    fun switchingViewsHidesOldMessagesAndAccountSpecificTabs() = runBlocking {
        val source = FakeMailSource(FakeMailSource.rows(3))
        source.tabs = listOf(SplitTabItem("primary", "Primary", 1))
        val controller = MailListController(source, { 0L }, pause = {})
        controller.show(MailQuery(10uL))
        assertTrue(controller.ui.value.tabs.isNotEmpty())
        controller.show(all)
        val ui = controller.ui.value
        assertTrue(ui.tabs.isEmpty())
        assertEquals(3, shownMail(true, null, ui, all).snapshot.total)
        val switched = shownMail(true, null, ui, all.copy(unified = UnifiedFolder.Sent))
        assertEquals(LoadState.Loading, switched.load)
        assertEquals(0, switched.snapshot.total)
    }
}
