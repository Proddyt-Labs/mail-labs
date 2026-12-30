// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.Manifest
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import kotlinx.coroutines.delay
import uniffi.mailcraft_mobile.Core
import uniffi.mailcraft_mobile.Event
import uniffi.mailcraft_mobile.NoticeGroup
import uniffi.mailcraft_mobile.NotificationRecord
import uniffi.mailcraft_mobile.NotificationTopic
import uniffi.mailcraft_mobile.NotifiedMessage

/** The tag every new-mail notification carries, so that its number never meets another kind's. */
internal const val MAIL_NOTIFICATION_TAG = "mail"

/** The tag of an account's group summary: its number is the account's, which no message's number can meet. */
internal const val MAIL_GROUP_TAG = "mail-group"

/** The tag every calendar-reminder notification carries. */
internal const val REMINDER_NOTIFICATION_TAG = "reminder"

/** The system's number for the core's notification [key]: both halves folded in, so nearby keys stay apart. */
internal fun notificationId(key: ULong): Int = (key xor (key shr Int.SIZE_BITS)).toInt()

/**
 * Whether to ask for the right to notify now: only on Android 13 and later (before, it is given at
 * install), only once there is an account to bring mail (never at a first start, before the owner
 * has signed in and the question means anything), only when it isn't given already, and only once
 * ever: a no is the owner's answer, and the system's settings are where it is changed.
 */
internal fun shouldAskForNotifications(sdk: Int, hasAccount: Boolean, askedBefore: Boolean, granted: Boolean): Boolean =
    sdk >= Build.VERSION_CODES.TIRAMISU && hasAccount && !askedBefore && !granted

/** Whether the app may post a new-mail notification: the right given, notifications on, the channel not off. */
internal fun mailNotificationsAllowed(context: Context, channelId: String = CHANNEL_MAIL): Boolean {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
        PackageManager.PERMISSION_GRANTED
    ) {
        return false
    }
    val manager = NotificationManagerCompat.from(context)
    if (!manager.areNotificationsEnabled()) return false
    val channel = manager.getNotificationChannel(channelId)
    return channel == null || channel.importance != NotificationManager.IMPORTANCE_NONE
}

/** Remembers that the owner was asked for the right to notify, so that it is asked once. */
internal class NotificationQuestion(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    val askedBefore: Boolean get() = prefs.getBoolean(ASKED, false)

    fun markAsked() {
        prefs.edit { putBoolean(ASKED, true) }
    }

    private companion object {
        const val PREFS = "notices"
        const val ASKED = "askedForNotifications"
    }
}

/**
 * Asks for the right to notify once [hasAccount] is true (the first account signed in), when
 * [shouldAskForNotifications] says so; [answered] hears the owner's answer.
 */
@Composable
internal fun AskForNotificationsOnce(hasAccount: Boolean, answered: () -> Unit) {
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { answered() }
    LaunchedEffect(hasAccount) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return@LaunchedEffect
        val question = NotificationQuestion(context)
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        if (shouldAskForNotifications(Build.VERSION.SDK_INT, hasAccount, question.askedBefore, granted)) {
            question.markAsked()
            ask.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}

/**
 * Shows the core's new-mail notifications. What one says is the core's own (a sender and subject
 * when it gives them, made plain and short there, else a count), and the core sends none when the
 * owner turned new-mail notifications off (`Core.setNotifyNewMail`, which follows the system's
 * switch for the app and for the channel). The notification is private: where the system hides
 * private content on the lock screen (its sensitive-content setting), only "New mail" shows there
 * and what the message says waits until the phone is unlocked; where the owner lets the lock
 * screen show all of it, the sender and subject show there too. Tapping one opens the app; a
 * notification about one message has the buttons the owner chose ([NoticeButtons]), none of which
 * does anything to the mail while the phone is locked ([NoticeButton.unlocksFirst], [noticeTriage]).
 */
internal class MailNotifier(
    private val context: Context,
    private val t: (String) -> String,
    /** The owner's privacy switch, read as each one is shown. */
    private val onlyNewMail: () -> Boolean = { false },
    /** The owner's Reminders switch, read as each one is shown: off, no calendar reminder is posted. */
    private val remindersOn: () -> Boolean = { true },
    /** The buttons the owner chose for new mail, read as each one is shown. */
    private val buttons: () -> NoticeButtons = { NoticeButtons(emptyList()) },
    /** Where each group's state is kept before its notification is shown (never in the notification). */
    private val store: NoticeStore? = null,
) {
    fun handle(event: Event) {
        if (event is Event.NoticeCancelled) return cancel(event.account, event.message)
        if (event !is Event.Notification) return
        val sent = event.notification
        if (!postsNotification(sent.topic, remindersOn())) return
        show(sent)
    }

    /** Takes away what the core says was read, moved or deleted: one message's notification, or the whole group. */
    private fun cancel(account: ULong, message: ULong?) {
        val manager = NotificationManagerCompat.from(context)
        if (message != null) {
            // (A word a button left in its place, "moved already", stays its full time.)
            val id = notificationId(message)
            val kept = manager.activeNotifications.any {
                val word = it.notification.category == NotificationCompat.CATEGORY_STATUS
                it.tag == MAIL_NOTIFICATION_TAG && it.id == id && word
            }
            if (!kept) manager.cancel(MAIL_NOTIFICATION_TAG, id)
        } else {
            store?.remove(account)
            manager.cancel(MAIL_GROUP_TAG, notificationId(account))
        }
    }

    /**
     * What a notification about one message has: swept away, it is not counted in its group any more;
     * and the owner's buttons, which carry its number alone (the version a locked screen shows has none).
     */
    private fun addMessageParts(builder: NotificationCompat.Builder, about: NotifiedMessage, group: NoticeGroup?) {
        if (group != null && !group.summary) {
            builder.setDeleteIntent(noticeDismissIntent(context, group.account, about.id))
        }
        buttons().chosen.forEach { button ->
            val press = noticePendingIntent(context, button, about)
            val action = NotificationCompat.Action.Builder(0, button.label(t), press)
                .setAuthenticationRequired(button.unlocksFirst)
                .build()
            builder.addAction(action)
        }
    }

    private fun show(sent: NotificationRecord) {
        val reminder = sent.topic == NotificationTopic.REMINDER
        val channel = if (reminder) CHANNEL_REMINDERS else CHANNEL_MAIL
        // Checked again here: the owner may have turned them off since the core was told.
        if (!mailNotificationsAllowed(context, channel)) return
        // The "New mail only" privacy switch is about mail; a reminder says what the core says.
        val record = if (reminder) sent else privateRecord(sent, onlyNewMail(), t("New mail"))
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent.makeMainActivity(ComponentName(context, MainActivity::class.java)),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val hidden = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(if (reminder) t("Reminders") else t("New mail"))
            .build()
        val builder = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(record.title)
            .setContentText(record.body)
            .setCategory(if (reminder) NotificationCompat.CATEGORY_REMINDER else NotificationCompat.CATEGORY_EMAIL)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(hidden)
            .setContentIntent(open)
            .setAutoCancel(true)
        val group = record.group.takeIf { !reminder }
        // A message's own notification queued before the privacy switch went on says nothing of the message now.
        if (!postsGroupRecord(group, onlyNewMail())) return
        // Kept first: a process that ends after the notification is shown still knows what it stood for.
        // (Posted whether or not it could be kept: a lost notification is worse than a count put right later.)
        if (group != null && group.state.isNotEmpty()) store?.save(group.account, group.state)
        if (group != null) groupOf(context, builder, group, onlyNewMail())
        record.message.takeIf { !reminder }?.let { addMessageParts(builder, it, group) }
        val notification = builder.build()
        try {
            val tag = noticeTag(reminder, group)
            NotificationManagerCompat.from(context).notify(tag, notificationId(record.key), notification)
        } catch (_: SecurityException) {
            // The right was taken away between the check and the post: nothing is shown.
        }
    }
}

/**
 * Whether a notification of [topic] is posted at all: new mail always (its own switches are the
 * system's and the core's), a calendar reminder only while the owner's Reminders switch is [remindersOn].
 */
internal fun postsNotification(topic: NotificationTopic, remindersOn: Boolean): Boolean =
    topic != NotificationTopic.REMINDER || remindersOn

/**
 * What a notification says: the core's words, or with the owner's privacy switch on only
 * [newMail] and nothing of the message, whatever the lock screen shows.
 */
internal fun privateRecord(record: NotificationRecord, onlyNewMail: Boolean, newMail: String): NotificationRecord =
    if (onlyNewMail) record.copy(title = newMail, body = "", message = null) else record

/**
 * Puts [builder] in its account's group: a message's own notification under the account's summary,
 * which sounds nothing when it is only an update ([NoticeGroup.quiet]). What the group stands for is
 * kept in the [NoticeStore], not in the notification. With the privacy switch ([onlyNewMail]) the group is the one
 * "New mail" notification and nothing else, so it is not grouped.
 */
internal fun groupOf(context: Context, builder: NotificationCompat.Builder, group: NoticeGroup, onlyNewMail: Boolean) {
    if (!onlyNewMail) {
        builder.setGroup(noticeGroupKey(group.account)).setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
    }
    if (!group.summary) return
    builder.setGroupSummary(!onlyNewMail)
        .setDeleteIntent(noticeDismissIntent(context, group.account, stood = stateMark(group.state)))
        // A tap opens the app and leaves the summary: it goes when its mail is read or the owner sweeps it away.
        .setAutoCancel(false)
        // (News sounds each time: with the privacy switch the summary is all there is to hear.)
        .setOnlyAlertOnce(group.quiet)
        .setSilent(group.quiet)
}

/**
 * Gives the core back the groups the [store] kept that the screen still shows (a summary, or a
 * message's notification when its summary is gone, which the core then tells again), so that nothing is
 * counted twice and what was read since is taken away; then tells it the swipes it has not heard of.
 */
internal suspend fun resumeNoticeGroups(context: Context, core: Core, store: NoticeStore) {
    val shown = context.getSystemService(NotificationManager::class.java)?.activeNotifications.orEmpty()
    val summaries = shown.filter { it.tag == MAIL_GROUP_TAG }.map { it.id }.toSet()
    val children = shown.filter {
        it.tag == MAIL_NOTIFICATION_TAG && it.notification.category != NotificationCompat.CATEGORY_STATUS
    }.mapNotNull { it.notification.group }.toSet()
    restoreNoticeGroups(store, { groupShown(it, summaries, children) }, core::resumeNotices) { delay(it) }
    tellSweeps(store, core::dismissNotice, core::forgetNotices)
}
