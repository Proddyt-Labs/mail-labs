// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.content.Context
import android.os.Build
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequest
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.PeriodicWorkRequest
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import uniffi.mailcraft_mobile.Core
import uniffi.mailcraft_mobile.CoreException
import uniffi.mailcraft_mobile.SyncSummary

/** The one periodic Send/Receive the system runs while the app is closed (unique by this name). */
internal const val SYNC_WORK = "mailcraft-background-sync"

/** How often the system is asked to run it (its shortest period); it may run later (Doze, low battery, no network). */
internal const val SYNC_EVERY_MINUTES = 15L

/** A failed run is tried again after this, doubling each time (the system caps it at five hours). */
internal const val SYNC_BACKOFF_MINUTES = 5L

/**
 * The time a run gives the core: well inside the ten minutes the system gives a worker, so that the
 * round is called off at a safe place and the mailbox saved before the system stops the worker.
 */
internal const val SYNC_BUDGET_MS = 4L * 60L * 1000L

/**
 * The request: every [SYNC_EVERY_MINUTES], only with a network and a battery that isn't low (the
 * system's own constraints; the core says "not now" itself on a metered or data-saving network it
 * is told of). Nothing of Google Play Services: WorkManager runs on the system's JobScheduler.
 */
internal fun syncRequest(): PeriodicWorkRequest =
    PeriodicWorkRequestBuilder<SyncWorker>(SYNC_EVERY_MINUTES, TimeUnit.MINUTES)
        .setConstraints(
            Constraints.Builder()
                .setRequiredNetworkType(NetworkType.CONNECTED)
                .setRequiresBatteryNotLow(true)
                .build(),
        )
        .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, SYNC_BACKOFF_MINUTES, TimeUnit.MINUTES)
        .build()

/**
 * Asks the system to run the background Send/Receive. Unique by [SYNC_WORK] and kept when it is
 * there already, so calling it at every start never makes a second one nor moves the first.
 */
internal fun scheduleBackgroundSync(context: Context) {
    WorkManager.getInstance(context)
        .enqueueUniquePeriodicWork(SYNC_WORK, ExistingPeriodicWorkPolicy.KEEP, syncRequest())
}

/** The one run that takes what the owner did to its server while the app is closed (unique by this name). */
internal const val SEND_WORK = "mailcraft-send-changes"

/** How often such a run is tried before the periodic one is left to it, and how long between two. */
internal const val MOST_SEND_TRIES = 3
internal const val SEND_BACKOFF_SECONDS = 30L

/**
 * The request: once, as soon as there is a network. On Android 12 and later ([sdk]) the system is
 * asked to run it at once (expedited, or as any other when the app has had its share); before, that
 * would take a foreground service, which this app has none of.
 */
internal fun sendRequest(sdk: Int = Build.VERSION.SDK_INT): OneTimeWorkRequest =
    OneTimeWorkRequestBuilder<SendWorker>()
        .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
        .setBackoffCriteria(BackoffPolicy.LINEAR, SEND_BACKOFF_SECONDS, TimeUnit.SECONDS)
        .apply {
            if (sdk >= Build.VERSION_CODES.S) setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
        }
        .build()

/**
 * Has what the owner did taken to its server now: the system may stop the app at any moment once
 * no window is on screen. Several asks share the run that is there already, which looks again
 * as it ends ([sendVerdict]); what is done in the moment after that look goes with the next ask,
 * or the periodic run.
 */
internal fun sendChangesSoon(context: Context) {
    WorkManager.getInstance(context).enqueueUniqueWork(SEND_WORK, ExistingWorkPolicy.KEEP, sendRequest())
}

/** What a run that takes changes to the server tells the system. */
internal enum class SendVerdict { Over, Again, Failed }

/**
 * What is said after a run that came to [outcome], its [tries] so far counted from 1: again while
 * something is still [waiting] (done meanwhile, or refused) or the run didn't go through, up to
 * [MOST_SEND_TRIES]; the periodic run has the rest.
 */
internal fun sendVerdict(outcome: RunOutcome, waiting: Boolean, tries: Int): SendVerdict = when {
    outcome == RunOutcome.NoCore -> SendVerdict.Failed
    outcome != RunOutcome.Retry && !waiting -> SendVerdict.Over
    tries < MOST_SEND_TRIES -> SendVerdict.Again
    else -> SendVerdict.Over
}

/** What a background run needs of the core: one round within a budget, and a save. */
internal interface SyncTarget {
    /** One round to its end or until [budgetMs] runs out; throws [CoreException] when it can't. */
    suspend fun backgroundSync(budgetMs: Long): SyncSummary

    /** Writes the mailbox; true when it is on disk. */
    suspend fun save(): Boolean

    /** Whether something the owner did still waits to go to its server (true when the core can't say). */
    suspend fun changesWaiting(): Boolean
}

/** What a background run came to, for the system's scheduler. */
internal enum class RunOutcome {
    /** The round ran (or had nothing to do) and the mailbox is saved. */
    Done,

    /** It failed in a way that may pass (the core said no, the save failed): try again later. */
    Retry,

    /** There is no core to run (the library didn't load, the mailbox couldn't be opened). */
    NoCore,

    /** Another run is under way in this process; this one leaves it to finish. */
    Busy,
}

/** One background run at a time in the process, whoever asks for it. */
private val running = Mutex()

/**
 * One background run: the round within [budgetMs], then a save whatever the round came to (what
 * it applied before failing is the owner's mail too). Never throws for what the core says.
 */
internal suspend fun runBackgroundSync(target: SyncTarget?, budgetMs: Long, lock: Mutex = running): RunOutcome {
    if (target == null) return RunOutcome.NoCore
    if (!lock.tryLock()) return RunOutcome.Busy
    return try {
        val synced = try {
            target.backgroundSync(budgetMs)
            true
        } catch (_: CoreException) {
            false
        }
        val saved = target.save()
        if (synced && saved) RunOutcome.Done else RunOutcome.Retry
    } finally {
        lock.unlock()
    }
}

/** [SyncTarget] over the app's one core and the hub that saves it. */
internal class CoreSyncTarget(
    private val core: Core,
    private val hub: AccountsHub,
    private val holds: FirstSyncHolds? = null,
) : SyncTarget {
    override suspend fun backgroundSync(budgetMs: Long): SyncSummary {
        // The worker's process may have started without a window: the accounts held back are said
        // to the core before its round, so that none of them is fetched (no round when one can't be).
        return afterHolds(holds) { core.backgroundSync(budgetMs.coerceAtLeast(0L).toULong()) }
    }

    override suspend fun save(): Boolean = hub.saveNow()

    override suspend fun changesWaiting(): Boolean = core.hasChangesWaiting()
}

/**
 * The system's worker. It never opens a core of its own: it asks the application for the one core
 * of the process (opening it, off the main thread, when no window has), so that two cores never
 * share the mailbox's folder, and the events the round raises (new mail, a sign-in to redo) reach
 * the same handlers a window's would.
 */
class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val app = applicationContext as? MailCraftApplication ?: return Result.failure()
        return when (runBackgroundSync(app.syncTarget(), SYNC_BUDGET_MS)) {
            RunOutcome.Done, RunOutcome.Busy -> Result.success()
            RunOutcome.Retry -> Result.retry()
            // (A periodic run that fails is run again at the next period; nothing is lost.)
            RunOutcome.NoCore -> Result.failure()
        }
    }
}

/** The system's worker for [sendRequest]: a run as [SyncWorker]'s, tried again soon while something waits. */
class SendWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val target = (applicationContext as? MailCraftApplication)?.syncTarget() ?: return Result.failure()
        val outcome = runBackgroundSync(target, SYNC_BUDGET_MS)
        return when (sendVerdict(outcome, target.changesWaiting(), runAttemptCount + 1)) {
            SendVerdict.Over -> Result.success()
            SendVerdict.Again -> Result.retry()
            SendVerdict.Failed -> Result.failure()
        }
    }
}

/** [Core.changesWaiting]; true when the core can't say: a run too many does no harm, a change left behind does. */
internal suspend fun Core.hasChangesWaiting(): Boolean =
    try {
        changesWaiting()
    } catch (_: CoreException) {
        true
    }

/** The application's one core as a [SyncTarget], once it is open; null when it couldn't be. */
internal suspend fun MailCraftApplication.syncTarget(): SyncTarget? {
    begin()
    val phase = started.first { it !is Phase.Loading }
    val opened = (phase as? Phase.Ready)?.value ?: return null
    return CoreSyncTarget(opened.core, opened.hub, opened.holds)
}
