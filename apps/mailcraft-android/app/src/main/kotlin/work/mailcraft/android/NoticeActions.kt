// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.app.KeyguardManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import uniffi.mailcraft_mobile.NotifiedMessage

/** The broadcast of a new-mail notification's button that acts without opening the app. */
internal const val ACTION_NOTICE_BUTTON = "work.mailcraft.android.notice.BUTTON"

/** The broadcast of an account's group being swept away: what it stood for is not counted in it again. */
internal const val ACTION_NOTICE_DISMISS = "work.mailcraft.android.notice.DISMISS"

private const val EXTRA_ACCOUNT = "account"
/** A message of the group swept away (absent: the whole group). */
private const val EXTRA_SWEPT = "swept"
/** Which state of the group a swept summary showed ([stateMark]). */
private const val EXTRA_STOOD = "stood"

/** The group's own number, from a dismissal's intent. */
internal fun readDismissedGroup(action: String?, account: Long?): ULong? =
    if (action == ACTION_NOTICE_DISMISS && account != null && account >= 0L) account.toULong() else null

/**
 * What a swipe of the account's group summary (or of one [message] of it) tells [NoticeActionReceiver].
 * The request code is the notification's own number, a message's folded apart from the summary's.
 */
internal fun noticeDismissIntent(
    context: Context,
    account: ULong,
    message: ULong? = null,
    stood: Int = 0,
): PendingIntent {
    val intent = Intent(context, NoticeActionReceiver::class.java)
        .setAction(ACTION_NOTICE_DISMISS)
        // (Another state, another address: a later summary never changes what a swipe of this one says.)
        .setData(Uri.fromParts(NOTICE_SCHEME, "group/$account/${message ?: "all/$stood"}", null))
        .putExtra(EXTRA_ACCOUNT, account.toLong())
        .putExtra(EXTRA_STOOD, stood)
    if (message != null) intent.putExtra(EXTRA_SWEPT, message.toLong())
    val code = if (message == null) notificationId(account) else notificationId(message) xor 1
    val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    return PendingIntent.getBroadcast(context, code, intent, flags)
}

/** The window's action for a new-mail notification's Reply. */
internal const val ACTION_NOTICE_REPLY = "work.mailcraft.android.notice.REPLY"

/** The way into the window a notification's Reply takes: an alias of [MainActivity] that is not exported. */
internal const val NOTICE_REPLY_ALIAS = "work.mailcraft.android.NoticeReply"

private const val NOTICE_SCHEME = "mailcraft-notice"
private const val EXTRA_BUTTON = "button"
private const val EXTRA_MESSAGE = "message"
private const val EXTRA_FOLDER = "folder"

/** What a notification's button asks for: the button, and the message with the folder it was told of in. */
internal data class NoticeAsk(val button: NoticeButton, val message: ULong, val folder: ULong)

/**
 * What an intent from a notification's button asks for, from its parts, none of them trusted to be
 * there: a known button that fits the [action] (Reply opens the window, the others act without it),
 * and a message and its folder. Anything else is nothing.
 */
internal fun readNoticeAsk(action: String?, button: String?, message: Long?, folder: Long?): NoticeAsk? {
    val chosen = NoticeButton.entries.firstOrNull { it.code == button } ?: return null
    if (message == null || folder == null) return null
    val fits = when (action) {
        ACTION_NOTICE_BUTTON -> chosen.triage() != null
        ACTION_NOTICE_REPLY -> chosen == NoticeButton.Reply
        else -> false
    }
    return if (fits) NoticeAsk(chosen, message.toULong(), folder.toULong()) else null
}

/** [readNoticeAsk] of [intent]; an intent whose extras will not unparcel is nothing. */
internal fun noticeAskOf(intent: Intent): NoticeAsk? = try {
    readNoticeAsk(
        intent.action,
        intent.getStringExtra(EXTRA_BUTTON),
        if (intent.hasExtra(EXTRA_MESSAGE)) intent.getLongExtra(EXTRA_MESSAGE, 0L) else null,
        if (intent.hasExtra(EXTRA_FOLDER)) intent.getLongExtra(EXTRA_FOLDER, 0L) else null,
    )
} catch (_: RuntimeException) {
    null
}

/**
 * The button [button] of the notification about [about]: Reply opens the window (through
 * [NOTICE_REPLY_ALIAS]), the others go to [NoticeActionReceiver]. Both not exported, immutable, and
 * told apart by their address (the message and the button) and their request code.
 */
internal fun noticePendingIntent(context: Context, button: NoticeButton, about: NotifiedMessage): PendingIntent {
    val reply = button == NoticeButton.Reply
    val target = if (reply) {
        Intent().setClassName(context, NOTICE_REPLY_ALIAS).setAction(ACTION_NOTICE_REPLY)
    } else {
        Intent(context, NoticeActionReceiver::class.java).setAction(ACTION_NOTICE_BUTTON)
    }
    val intent = target
        .setData(Uri.fromParts(NOTICE_SCHEME, "${about.id}/${button.code}", null))
        .putExtra(EXTRA_BUTTON, button.code)
        .putExtra(EXTRA_MESSAGE, about.id.toLong())
        .putExtra(EXTRA_FOLDER, about.folder.toLong())
    val code = noticeRequestCode(about.id, button)
    val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    return if (reply) {
        PendingIntent.getActivity(context, code, intent, flags)
    } else {
        PendingIntent.getBroadcast(context, code, intent, flags)
    }
}

/** A request code of its own for each message and button. */
internal fun noticeRequestCode(message: ULong, button: NoticeButton): Int =
    notificationId(message) * NoticeButton.entries.size + button.ordinal

/** How long a notification's button waits for the core to open (the system gives a receiver little time). */
internal const val NOTICE_CORE_WAIT_MS = 8_000L

/** The longest a notification's button holds its broadcast open, whatever it waits for. */
internal const val NOTICE_BUDGET_MS = 20_000L

/** Takes away the new-mail notification about [message]: its button did what it says, or its Reply was taken up. */
internal fun cancelMailNotice(context: Context, message: ULong) {
    NotificationManagerCompat.from(context).cancel(MAIL_NOTIFICATION_TAG, notificationId(message))
}

/** How long the word a button leaves in its notification's place stays before it goes by itself. */
internal const val NOTICE_CONFIRM_MS = 4_000L

/** What a notification's button came to. */
internal enum class NoticeOutcome { Done, Moved, Failed }

/**
 * The word a notification's button leaves in its place when it did nothing, and why; nothing of the
 * message. Null when it did what it says: the notification is then taken away.
 */
internal fun noticeConfirmation(outcome: NoticeOutcome, texts: Texts): String? = when (outcome) {
    NoticeOutcome.Failed -> texts.t("That did not work.")
    NoticeOutcome.Moved -> texts.t("The message was moved or deleted already")
    NoticeOutcome.Done -> null
}

/**
 * The change [ask] makes to its message, or null when it makes none: a Reply, or any button while
 * the phone is locked ([deviceLocked]; not known counts as locked).
 */
internal fun noticeTriage(ask: NoticeAsk, deviceLocked: Boolean?): Triage? =
    if (deviceLocked == false) ask.button.triage() else null

/**
 * Puts [said] in the place of the notification about [message]: the same notification, quiet, saying
 * nothing of the message, and gone by itself after [NOTICE_CONFIRM_MS] (or swiped away).
 */
internal fun confirmMailNotice(context: Context, message: ULong, said: String) {
    val notification = NotificationCompat.Builder(context, CHANNEL_MAIL)
        .setSmallIcon(R.drawable.ic_notification)
        .setContentTitle(said)
        .setCategory(NotificationCompat.CATEGORY_STATUS)
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setTimeoutAfter(NOTICE_CONFIRM_MS)
        .setAutoCancel(true)
        .build()
    try {
        NotificationManagerCompat.from(context).notify(MAIL_NOTIFICATION_TAG, notificationId(message), notification)
    } catch (_: SecurityException) {
        // The right to notify was taken away meanwhile: nothing is shown.
    }
}

/**
 * The buttons of a new-mail notification that act without opening the app (Delete, Archive, Mark as
 * read, Flag, Junk). Not exported: only the app's own notifications reach it. Nothing is done while
 * the phone is locked ([noticeTriage]).
 */
class NoticeActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == ACTION_NOTICE_DISMISS) dismissed(context, intent) else pressed(context, intent)
    }

    /** A swipe of a group's summary, or of one message of it: the core stops counting what was swept. */
    private fun dismissed(context: Context, intent: Intent) {
        val account = try {
            val sent = if (intent.hasExtra(EXTRA_ACCOUNT)) intent.getLongExtra(EXTRA_ACCOUNT, -1L) else null
            readDismissedGroup(intent.action, sent)
        } catch (_: RuntimeException) {
            null
        }
        val sweptId = if (intent.hasExtra(EXTRA_SWEPT)) intent.getLongExtra(EXTRA_SWEPT, -1L) else -1L
        val swept = sweptId.takeIf { it >= 0L }?.toULong()
        val app = context.applicationContext as? MailCraftApplication
        if (account == null || app == null) return
        val pending = goAsync()
        app.forgetNoticeGroup(account, swept, intent.getIntExtra(EXTRA_STOOD, 0)) { pending.finish() }
    }

    private fun pressed(context: Context, intent: Intent) {
        val ask = noticeAskOf(intent) ?: return
        val triage = noticeTriage(ask, context.getSystemService(KeyguardManager::class.java)?.isDeviceLocked) ?: return
        val app = context.applicationContext as? MailCraftApplication ?: return
        val pending = goAsync()
        app.runNoticeButton(triage, ask.message, ask.folder) { pending.finish() }
    }
}
