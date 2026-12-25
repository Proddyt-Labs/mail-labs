// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.ui.Modifier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class MailRowAccountTest {
    private val accounts = listOf(
        AccountItem(1uL, "Ada", "work@example.org", emptyList(), color = 0xD13B3Bu),
        AccountItem(2uL, "Ada", "home@example.org", emptyList(), color = 0x2F6FD0u),
    )

    @Test
    fun unifiedRowsUseTheOwningAccountsColourRegardlessOfDisplayNameAndOrder() {
        for (kind in UnifiedFolder.entries) {
            val markers = rowAccounts(MailQuery(0uL, unified = kind), accounts.reversed())
            assertEquals(0x2F6FD0u, markers[2uL]?.color)
            assertEquals(0xD13B3Bu, markers[1uL]?.color)
            assertEquals("Unread, work@example.org", accountDescription("Unread", markers[1uL]))
            assertEquals("home@example.org", accountDescription("", markers[2uL]))
            assertNull(markers[0uL])
        }
    }

    @Test
    fun mixedSearchOnlyMarksRowsWhenAccountsCanMix() {
        val query = MailQuery(1uL, search = "project", everywhere = true)
        assertEquals(0x2F6FD0u, rowAccounts(query, accounts)[2uL]?.color)
        assertTrue(rowAccounts(query.copy(everywhere = false), accounts).isEmpty())
        assertTrue(rowAccounts(query.copy(search = "  "), accounts).isEmpty())
        assertTrue(rowAccounts(query, accounts.take(1)).isEmpty())
        assertTrue(rowAccounts(null, accounts).isEmpty())
    }

    @Test
    fun noColourSkipsDrawingAndKeepsTheAccessibleName() {
        val query = MailQuery(0uL, unified = UnifiedFolder.Inbox)
        val marker = rowAccounts(query, accounts + AccountItem(3uL, "Shared", "", emptyList()))[3uL]
        assertSame(Modifier, Modifier.accountStripe(marker?.color))
        assertEquals("Shared", accountDescription("", marker))
        assertEquals("Unread", accountDescription("Unread", null))
    }
}
