// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

/** The engine's All Accounts views. A view never supplies a folder id to a message action. */
internal enum class UnifiedFolder(val code: String) {
    Inbox("inbox"),
    Drafts("drafts"),
    Sent("sent"),
    Deleted("deleted"),
    Archive("archive"),
    ;

    fun label(texts: Texts): String = when (this) {
        Inbox -> texts.t("All Inboxes")
        Drafts -> texts.t("All Drafts")
        Sent -> texts.t("All Sent Items")
        Deleted -> texts.t("All Deleted Items")
        Archive -> texts.t("All Archives")
    }

    /** Match the first top-level folder of this kind per account, just as unified::folders does. */
    fun unread(accounts: List<AccountItem>): ULong? {
        if (accounts.size < 2) return null
        val folders = accounts.mapNotNull { account ->
            account.folders.firstOrNull { it.kind == code && it.parent == null }
        }
        return folders.takeIf { it.isNotEmpty() }?.sumOf { it.unread.toULong() }
    }
}

/** A fresh multi-account mailbox starts in All Inboxes. Keep explicit single-folder choices. */
internal fun MailQuery.resolve(outline: MailboxOutline): MailQuery? {
    val selected = unified ?: UnifiedFolder.Inbox.takeIf { folder == 0uL }
    if (selected != null && selected.unread(outline.accounts) != null) {
        return copy(folder = 0uL, split = "", unified = selected)
    }
    if (unified == null && outline.accounts.any { a -> a.folders.any { it.id == folder } }) return this
    return outline.inboxId?.let { inbox ->
        if (folder == 0uL && unified == null) copy(folder = inbox) else MailQuery(inbox)
    }
}
