// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import uniffi.mailcraft_mobile.NoticeGroup

/**
 * Whether a notification of a group is posted: with the privacy switch the group is its summary alone, so
 * a message's own notification is not, whenever it was queued.
 */
internal fun postsGroupRecord(group: NoticeGroup?, onlyNewMail: Boolean): Boolean =
    group == null || group.summary || !onlyNewMail

/** What an account's notifications are grouped under. */
internal fun noticeGroupKey(account: ULong): String = "mail-account-$account"

/** Whether [account]'s group is on the screen: its summary, or a message's notification grouped under its key. */
internal fun groupShown(account: ULong, summaries: Set<Int>, childGroups: Set<String>): Boolean =
    notificationId(account) in summaries || noticeGroupKey(account) in childGroups

/** The tag a notification is posted under: a reminder's, a group summary's, or a message's. */
internal fun noticeTag(reminder: Boolean, group: NoticeGroup?): String = when {
    reminder -> REMINDER_NOTIFICATION_TAG
    group?.summary == true -> MAIL_GROUP_TAG
    else -> MAIL_NOTIFICATION_TAG
}
