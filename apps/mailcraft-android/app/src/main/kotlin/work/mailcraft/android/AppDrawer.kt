// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

private val Indent = 16.dp
private val ItemGutter = 12.dp
private val HeaderGutter = 28.dp

/**
 * The ☰ drawer: each account with its folders (as the core's folder query lists them, with their
 * unread counts), and Settings pinned at the bottom whatever the length of the list.
 */
@Composable
@Suppress("LongParameterList")
internal fun AppDrawer(
    texts: Texts,
    accounts: List<AccountItem>,
    selectedFolder: ULong?,
    onFolder: (AccountItem, FolderItem) -> Unit,
    onAddAccount: () -> Unit,
    onSettings: () -> Unit,
    selectedUnified: UnifiedFolder? = null,
    onUnified: (UnifiedFolder) -> Unit = {},
) {
    ModalDrawerSheet {
        Column(modifier = Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            AllAccounts(texts, accounts, selectedUnified, onUnified)
            accounts.forEach { account ->
                AccountHeader(account)
                account.folders.forEach { folder ->
                    FolderRow(texts, folder, selected = folder.id == selectedFolder) { onFolder(account, folder) }
                }
            }
        }
        HorizontalDivider()
        NavigationDrawerItem(
            label = { Text(texts.t("Add account")) },
            icon = { Icon(AppIcons.Add, contentDescription = null) },
            selected = false,
            onClick = onAddAccount,
            modifier = Modifier.padding(NavigationDrawerItemDefaultsPadding),
        )
        NavigationDrawerItem(
            label = { Text(texts.t("Settings")) },
            icon = { Icon(AppIcons.Settings, contentDescription = null) },
            selected = false,
            onClick = onSettings,
            modifier = Modifier.padding(NavigationDrawerItemDefaultsPadding),
        )
    }
}

private val NavigationDrawerItemDefaultsPadding = PaddingValues(horizontal = ItemGutter, vertical = 8.dp)

@Composable
private fun AllAccounts(
    texts: Texts,
    accounts: List<AccountItem>,
    selected: UnifiedFolder?,
    onSelect: (UnifiedFolder) -> Unit,
) {
    val views = UnifiedFolder.entries.mapNotNull { kind -> kind.unread(accounts)?.let { kind to it } }
    if (views.isEmpty()) return
    Text(
        texts.t("All Accounts"),
        style = MaterialTheme.typography.titleMedium,
        modifier = Modifier.padding(horizontal = HeaderGutter, vertical = 12.dp),
    )
    views.forEach { (kind, count) ->
        NavigationDrawerItem(
            label = { Text(kind.label(texts), maxLines = 1, overflow = TextOverflow.Ellipsis) },
            icon = { Icon(kind.icon(), contentDescription = null) },
            badge = { UnreadCount(texts, count) },
            selected = kind == selected,
            onClick = { onSelect(kind) },
            modifier = Modifier.padding(horizontal = ItemGutter),
        )
    }
    HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
}

private fun UnifiedFolder.icon() = when (this) {
    UnifiedFolder.Inbox -> AppIcons.Mail
    UnifiedFolder.Drafts -> ListIcons.Drafts
    UnifiedFolder.Sent -> ListIcons.Read
    UnifiedFolder.Deleted -> ListIcons.Delete
    UnifiedFolder.Archive -> ListIcons.Archive
}

@Composable
private fun UnreadCount(texts: Texts, count: ULong) {
    if (count == 0uL) return
    val unread = texts.tn(count, "{n} unread message", "{n} unread messages")
    Text(count.toString(), modifier = Modifier.semantics { contentDescription = unread })
}

@Composable
private fun AccountHeader(account: AccountItem) {
    Column(modifier = Modifier.fillMaxWidth().padding(horizontal = HeaderGutter, vertical = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            account.color?.let { AccountDot(it) }
            Text(
                account.name,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            account.email,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun FolderRow(texts: Texts, folder: FolderItem, selected: Boolean, onClick: () -> Unit) {
    NavigationDrawerItem(
        label = { Text(folder.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        icon = { Icon(AppIcons.Folder, contentDescription = null) },
        badge = { UnreadCount(texts, folder.unread.toULong()) },
        selected = selected,
        onClick = onClick,
        modifier = Modifier.padding(start = Indent * folder.depth, end = 0.dp).padding(horizontal = ItemGutter),
    )
}
