// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.app.Activity
import android.app.Application
import android.os.Bundle
import android.util.Log
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.mailcraft_mobile.Core
import uniffi.mailcraft_mobile.CoreException
import uniffi.mailcraft_mobile.Event
import uniffi.mailcraft_mobile.removeMailbox

/** The tag of the device log's lines on how long Send/Receive took (`adb logcat -s MailCraftSync`). */
private const val SYNC_LOG_TAG = "MailCraftSync"

/** The Rust core and what the app built on it, once both are ready. */
internal class Opened(
    val core: Core,
    val hub: AccountsHub,
    val mail: MailListController,
    val settings: SettingsController,
    /** New accounts whose first sync the owner said "Not now" to, held back over a restart. */
    val holds: FirstSyncHolds,
)

/** What starting the Rust core has come to: under way, the core, or why there is none. */
internal typealias Started = Phase<Opened>

/** Holds the one [Core] for the life of the process. */
class MailCraftApplication : Application() {
    /** Where the sign-in's redirect lands ([RedirectActivity]). */
    internal val handback by lazy { SignInHandback(pendingSignIn) }
    private val pendingSignIn by lazy { PendingSignIn(File(noBackupFilesDir, "pending-signin")) }
    private val foreground = ForegroundActivity()

    /** Every window of the app, to start over when the data on the phone was removed. */
    internal val windows = AppWindows(AndroidWindows(this))

    /** Outlives every window: the sign-in, the account work and the save in `onStop` run here. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** The one reader of the core's events (a window never reads them itself). */
    private val events = EventDispatcher()

    /** Opening the core: off the main thread, and nothing touches the core before it is ready. */
    private val startup = Startup<Opened>(scope)

    /** Where starting the core stands; [begin] it first. */
    internal val started: StateFlow<Started> get() = startup.state

    override fun onCreate() {
        super.onCreate()
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityResumed(activity: Activity) {
                foreground.resumed(activity)
                // The owner may have turned notifications on or off in the system's settings meanwhile.
                followNotificationSwitch()
            }

            override fun onActivityPaused(activity: Activity) = foreground.paused(activity)

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = windows.created(activity)

            override fun onActivityStarted(activity: Activity) = Unit

            override fun onActivityStopped(activity: Activity) = saveNow()

            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

            override fun onActivityDestroyed(activity: Activity) = windows.destroyed(activity)
        })
        // Copies of attachments written for other programs to open are kept a day, not for good.
        runCatching { OpenedFiles(this).clearOld() }
        // A removal that was cut short is finished now, whatever the app was started for.
        if (removals.underWay) {
            windows.finishing()
            begin()
        }
    }

    private val removals by lazy { Removals(this) }

    /** What came of a removal that an earlier run of the app began, for the page that says so. */
    private var finished: Removal = Removal.Idle

    /**
     * Finishes a removal that was cut short, before a core is opened on what is left of the mailbox.
     * One that still can't be finished is said and asked about, and tried again at the next start.
     */
    private suspend fun finishLastRemoval(io: CoroutineDispatcher = Dispatchers.IO) {
        finished = finishRemoval(removals) {
            // (First: no account is added before this is over, whatever goes wrong here.)
            cacheGate.close()
            val run = removalRun(screens = {}, windows = windows::endOld)
            withContext(Dispatchers.Main) { run.run { withContext(io) { removeMailboxFiles() } } }
        }
    }

    private fun removeMailboxFiles(): Boolean =
        try {
            DeviceHolds(this).save(emptySet())
            removeMailbox(mailboxFolder.path)
            true
        } catch (_: CoreException) {
            false
        } catch (_: LinkageError) {
            false
        }

    private val mailboxFolder get() = File(noBackupFilesDir, "mailbox")

    /** Starts the core, the first time a window asks; later calls change nothing. */
    internal fun begin() {
        startup.begin(
            open = {
                finishLastRemoval()
                open()
            },
            ready = ::wire,
        )
    }

    /**
     * Tells the core whether new mail is to raise notifications: the system's switch for the app and
     * for its mail channel, and the right to notify, are the owner's choice, and the core builds no
     * notification the owner turned off.
     */
    internal fun followNotificationSwitch() {
        val ready = startup.readyOrNull() ?: return
        runCatching { ready.core.setNotifyNewMail(mailNotificationsAllowed(applicationContext)) }
    }

    /** Keeps the system's alarms in step with the core's next reminders. */
    private val reminders by lazy {
        ReminderScheduler(
            AndroidAlarms(this),
            PrefsReminderStore(this),
            System::currentTimeMillis,
        ) { DeviceSwitches(this).load().reminders }
    }

    /** Sets the reminders' alarms again from [core], off the caller's way. */
    private fun refreshRemindersSoon(core: Core) {
        scope.launch { reminders.refresh(ReminderWords.from(core::t)) { askSchedule(core, it) } }
    }

    /**
     * Sets the reminders' alarms again from the one core, opening it when no window has (after a
     * restart, an update, a change of the clock or the zone): true when they were set, false
     * when the core couldn't say (worth trying again), null when there is no core.
     */
    internal suspend fun refreshRemindersNow(): Boolean? {
        begin()
        val opened = (started.first { it !is Phase.Loading } as? Phase.Ready)?.value ?: return null
        return reminders.refresh(ReminderWords.from(opened.core::t)) { askSchedule(opened.core, it) }
    }

    /**
     * A new-mail notification's button ([NoticeActionReceiver]): [triage] made to [message] with the
     * one core, opened when no window has (waited for no longer than [NOTICE_CORE_WAIT_MS]), in turn
     * with the list's commands, and only while the message is still in the [folder] it was told of
     * in (the core looks and acts in one step: one deleted twice would be gone for good). The mailbox
     * is saved before the notification says it is done, so that the change outlives the process, and
     * the system is asked for a run that takes it to the server now ([sendChangesSoon]). The notification is
     * then taken away; when nothing could be done, a short word says so in its place
     * ([confirmMailNotice]). [finished] is called when it is over, or after [NOTICE_BUDGET_MS] at the
     * latest (the system gives a receiver little time; what is under way then goes on while the
     * process lasts).
     */
    internal fun runNoticeButton(
        triage: Triage,
        message: ULong,
        folder: ULong,
        finished: () -> Unit,
    ) {
        val over = AtomicBoolean(false)
        val finish = { if (over.compareAndSet(false, true)) finished() }
        val work = scope.launch {
            var outcome = NoticeOutcome.Failed
            var texts: Texts? = null
            try {
                begin()
                val phase = withTimeoutOrNull(NOTICE_CORE_WAIT_MS) { started.first { it !is Phase.Loading } }
                val opened = (phase as? Phase.Ready)?.value ?: return@launch
                texts = CoreTexts(opened.core)
                val acted = try {
                    opened.mail.inTurn({ opened.core.noticeCommand(message, folder, triage.command()) }) { it }
                } catch (_: CoreException) {
                    return@launch
                }
                if (opened.hub.saveNow()) outcome = if (acted) NoticeOutcome.Done else NoticeOutcome.Moved
                if (acted) runCatching { sendChangesSoon(applicationContext) }
            } finally {
                val said = noticeConfirmation(outcome, texts ?: EnglishTexts)
                if (said == null) {
                    cancelMailNotice(applicationContext, message)
                } else {
                    confirmMailNotice(applicationContext, message, said)
                }
                finish()
            }
        }
        val budget = scope.launch {
            delay(NOTICE_BUDGET_MS)
            finish()
        }
        work.invokeOnCompletion { budget.cancel() }
    }

    /** The owner swept an account's group of new-mail notifications, or one [message], away: no longer counted. */
    internal fun forgetNoticeGroup(account: ULong, message: ULong?, stood: Int, finished: () -> Unit) {
        val over = AtomicBoolean(false)
        val finish = { if (over.compareAndSet(false, true)) finished() }
        // Written before anything else: a process that ends before the core hears of it tells it at the next start.
        val sweep = notices.sweep(account, message, stood)
        if (sweep == null) return finish()
        val work = scope.launch {
            begin()
            val phase = started.first { it !is Phase.Loading }
            val core = (phase as? Phase.Ready)?.value?.core ?: return@launch
            // (Else a group given back after this would count again what was swept away.)
            noticesBack?.join()
            tellSweep(notices, sweep, core::dismissNotice, core::forgetNotices)
        }
        // (The system gives a receiver little time; the work goes on after it while the process lasts.)
        val budget = scope.launch {
            delay(NOTICE_BUDGET_MS)
            finish()
        }
        work.invokeOnCompletion {
            budget.cancel()
            finish()
        }
    }

    /** What is kept of the new-mail groups, and of swipes the core has not heard of (private, never backed up). */
    internal val notices by lazy { NoticeStore(File(noBackupFilesDir, "notices")) }

    /** The groups still on the screen being given back to the core at the start ([resumeNoticeGroups]). */
    @Volatile
    private var noticesBack: Job? = null

    /**
     * The mailbox is written when no window is on screen: the system may end the process after it.
     * (A core still opening has nothing of the owner's to write yet.)
     */
    internal fun saveNow() {
        val ready = startup.readyOrNull() ?: return
        // (A failure is shown and tried again; the core says so itself too, with a SaveFailed event.)
        scope.launch {
            ready.hub.saveNow()
            // What was done last goes to its server now: the system may freeze the app from here on.
            if (ready.core.hasChangesWaiting()) runCatching { sendChangesSoon(applicationContext) }
        }
    }

    // Setting up the system's certificate check and opening the core can each fail without
    // being a bug in the app (the library did not load, the platform refused), so a failure is
    // an answer for the screen to show and never a crash. Runs on a background thread.
    @Suppress("TooGenericExceptionCaught")
    private fun open(): Opened? =
        try {
            Bridge.initVerifier(applicationContext)
            // The core keeps the mailbox itself: opened from here (a phone that has one keeps it),
            // saved after a change, at `saveNow` and when it ends. Private and left out of every
            // backup (the manifest's rules), as the mail is private.
            // The accounts the owner said "Not now" to are held from the core's opening, before
            // anything of its own starts (the core keeps them in memory only).
            val platform = AndroidPlatform(applicationContext, handback, foreground::get)
            val core = Core.openHolding(
                platform,
                mailboxFolder.path,
                DeviceHolds(applicationContext).load().toList(),
            )
            createChannels(applicationContext, channelSpecs(core::t))
            // (Made after the hub, which keeps the mailbox for it; the hub's first sync asks it for room,
            // and is set before this returns, so before any sign-in can end.)
            var settings: SettingsController? = null
            val holds = FirstSyncHolds(DeviceHolds(applicationContext)) { account, held ->
                core.holdBackgroundSync(account, held)
            }
            val hub = AccountsHub(
                api = AccountsAfterRemoval(CoreAccounts(core, handback), CoreTexts(core)),
                texts = CoreTexts(core),
                scope = scope,
                save = { core.saveNow() },
                copy = { text -> copyToClipboard(applicationContext, text) },
                sync = { account -> core.refreshMail(account) },
                mailIn = { account -> core.mailIn(account) },
                firstRound = { core.syncKeepingHolds() },
                roomFor = { account, storageMb -> settings?.roomForFirstSync(account, storageMb) ?: false },
                holds = holds,
            )
            val mail = MailListController(CoreMailSource(core))
            val made = SettingsController(
                api = CoreSettings(
                    core = core,
                    store = DeviceSwitches(applicationContext),
                    dir = noBackupFilesDir,
                    keep = { hub.saveNow() },
                    changed = { refreshRemindersSoon(core) },
                    holds = holds,
                    removal = removalRun(
                        callOff = hub.controller::callOff,
                        screens = {
                            hub.forget()
                            mail.forget()
                        },
                        windows = { windows.startOver(foreground.get()) },
                    ),
                ),
                scope = scope,
                finished = finished,
            )
            settings = made
            Opened(core, hub, mail, made, holds)
        } catch (_: CoreException) {
            null
        } catch (_: LinkageError) {
            null
        } catch (_: RuntimeException) {
            null
        }

    /** A removal of all the data on the phone: what the app keeps beside the core's mailbox, and its mark. */
    private fun removalRun(screens: () -> Unit, windows: () -> Unit, callOff: () -> Unit = {}) = RemovalRun(
        removals,
        cacheGate,
        callOff = callOff,
        phone = PhoneStores(
            PhoneFolders(applicationContext),
            AndroidPhoneSystem(applicationContext),
            DevicePicturePrefs(applicationContext),
            notices,
            reminders,
            pendingSignIn,
            screens,
            windows,
        )::forgetAll,
    )

    /** Wires the core that was opened to the rest of the app, on the main thread, before anything else sees it. */
    @Suppress("TooGenericExceptionCaught")
    private fun wire(opened: Opened): Boolean =
        try {
            // The address the sign-in's page comes back to goes to the core as it is.
            handback.sink = opened.core::handBackRedirect
            handback.interrupted = opened.hub.controller::signInInterrupted
            events.register(opened.hub::handle)
            val onlyNewMail = { DeviceSwitches(applicationContext).load().newMailOnly }
            val remindersOn = { DeviceSwitches(applicationContext).load().reminders }
            val buttons = { DeviceNoticeButtons(applicationContext).load() }
            val notifier = MailNotifier(applicationContext, opened.core::t, onlyNewMail, remindersOn, buttons, notices)
            events.register(notifier::handle)
            // The words of what a background round says (a notification's "New mail") are the
            // window's language even when no window has opened (the owner's saved choice first).
            opened.core.setLanguage(LanguageChoice.inUse(this))
            opened.core.setNotifyNewMail(mailNotificationsAllowed(applicationContext))
            // The owner's privacy switch: a notification says "New mail" and nothing of the message.
            followSwitches(opened.core, DeviceSwitches(applicationContext).load())
            events.register { event -> opened.mail.handle(event, scope) }
            // A pull to refresh is the hub's Send/Receive: the list shows its spinner and its word.
            opened.mail.follow(opened.hub.syncing, opened.hub.syncNotice, opened.hub::syncNoticeShown, scope)
            // The reminders' alarms follow the core's schedule: at every open, and when it changed.
            events.register { event -> if (event is Event.ReminderScheduleChanged) refreshRemindersSoon(opened.core) }
            // How long each part of Send/Receive took, for `adb logcat -s MailCraftSync`: numbers and
            // account numbers only, never anything of the mail.
            events.register { event -> if (event is Event.SyncLog) Log.i(SYNC_LOG_TAG, event.line) }
            events.launchIn(scope) { nextEvent(opened.core) }
            // The core keeps the holds in memory only: the ones the owner left say so again at every start.
            // The holds were given at the opening; said again here, an account that has gone is
            // forgotten (one that fails here is said again before the background's round).
            scope.launch { opened.holds.reapply() }
            // The new-mail groups still on the screen from before this start are given back to the core.
            noticesBack = scope.launch { resumeNoticeGroups(applicationContext, opened.core, notices) }
            refreshRemindersSoon(opened.core)
            // Send/Receive while the app is closed: one periodic run, kept if it is there already.
            // (WorkManager not starting is no reason to refuse the core: the window still works.)
            runCatching { scheduleBackgroundSync(applicationContext) }
            true
        } catch (_: RuntimeException) {
            false
        }
}

/** The next event of the core's stream; null when the stream is over or the core can't say. */
internal suspend fun nextEvent(core: Core): uniffi.mailcraft_mobile.Event? =
    try {
        core.nextEvent()
    } catch (_: CoreException) {
        null
    }
