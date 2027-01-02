// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import java.io.File
import java.io.IOException
import java.util.UUID
import uniffi.mailcraft_mobile.CoreException

/** A swipe not yet told to the core: of one [message], or (no message) of the summary, which stood for [state]. */
internal data class Sweep(val account: ULong, val message: ULong?, val state: String)

/** Tells one state of a group from another in a summary's swipe, naming no message. */
internal fun stateMark(state: String): Int = state.hashCode()

/** A group kept from an earlier run, to give back to the core; [file] is its own file, gone once it is given back. */
internal class Kept(val account: ULong, val state: String, internal val file: File)

/**
 * What the app keeps of the new-mail groups between runs, in files of its own in the app's private
 * no-backup folder (so never in a notification, where a message's number would show, and never in a
 * backup): for each account the group's state as the core gave it (digits, points and commas: numbers
 * only, no text of a message) and the one before it (a swipe of the summary shown a moment ago still
 * says what that one stood for), and the swipes the core has not heard of yet. Written before the
 * notification is shown and before a receiver finishes, so that a process that ends loses nothing.
 * A group of an earlier run waits in a file of its own until the core has taken it back, so that
 * nothing written meanwhile can lose it. Bounded; a missing or damaged file is nothing, never a crash.
 */
// The groups and the swipes of one folder, under one lock.
@Suppress("TooManyFunctions")
internal class NoticeStore(private val dir: File) {
    private val groups = File(dir, "groups")
    private val before = File(dir, "before")
    private val kept = File(dir, "kept")
    private val sweeps = File(dir, "sweeps")

    /** The last two states of each account (now, before it), whether or not they could be written. */
    private val recent = mutableMapOf<ULong, Pair<String, String?>>()

    /** The kept files of earlier runs that the core has taken back: they go when a newer state is kept. */
    private val given = mutableSetOf<File>()

    /** The groups of earlier runs (at most [MOST_KEPT]) that have not been given back: gone once [restored]. */
    @Synchronized
    fun load(): List<Kept> {
        for (file in groups.listFiles().orEmpty()) {
            val account = file.name.toULongOrNull()
            val room = kept.isDirectory || kept.mkdirs()
            // (One that cannot be moved aside stays where it is, for the next start.)
            if (account == null) file.delete() else if (room) file.renameTo(File(kept, "$account-${UUID.randomUUID()}"))
        }
        val all = kept.listFiles().orEmpty().sortedByDescending { it.lastModified() }
        all.drop(MOST_KEPT).forEach { it.delete() }
        return all.take(MOST_KEPT).mapNotNull { file ->
            val account = file.name.substringBefore('-').toULongOrNull()
            val state = read(file)?.takeIf { it.isNotEmpty() && plain(it) }
            if (account == null || state == null) {
                file.delete()
                null
            } else {
                Kept(account, state, file)
            }
        }
    }

    /**
     * [group] was given back to the core: its file stays until a newer state of its account is kept,
     * and goes at once when one was kept meanwhile (else the next start would bring both back).
     */
    @Synchronized
    fun restored(group: Kept) {
        if (current(group.account) != null) group.file.delete() else given += group.file
    }

    /** [group] is let go of: nobody shows it. */
    @Synchronized
    fun discard(group: Kept) {
        group.file.delete()
    }

    /** Whether a group of [account] from an earlier run would come back at the next start (given back or not). */
    @Synchronized
    fun hasKept(account: ULong): Boolean = keptOf(account).isNotEmpty()

    private fun dropGiven(account: ULong) {
        keptOf(account).filter { it in given }.forEach {
            it.delete()
            given -= it
        }
    }

    private fun keptOf(account: ULong): List<File> =
        kept.listFiles().orEmpty().filter { it.name.substringBefore('-') == account.toString() }

    /** The state kept for [account] now, if any. */
    @Synchronized
    fun current(account: ULong): String? = read(File(groups, account.toString()))?.takeIf { plain(it) }

    /** Keeps [state] for [account], the one before it beside it; false when it is not kept. */
    @Synchronized
    fun save(account: ULong, state: String): Boolean {
        if (state.length > MAX_STATE || !plain(state)) return false
        val now = recent[account]?.first ?: current(account)
        if (now != null && now != state) {
            recent[account] = state to now
            write(File(before, account.toString()), now)
        } else if (now == null) {
            recent[account] = state to null
        }
        val written = write(File(groups, account.toString()), state)
        if (written) dropGiven(account)
        return written
    }

    /** [account]'s group is over: what is kept of it goes, but not a group of an earlier run still to be given back. */
    @Synchronized
    fun remove(account: ULong) {
        File(groups, account.toString()).delete()
        File(before, account.toString()).delete()
        recent -= account
        dropGiven(account)
    }

    /**
     * Notes the owner's swipe before anything else is done with it. A summary's swipe sweeps what that
     * summary stood for ([stood] is its [stateMark]): the kept state or the one before it, or a group of an
     * earlier run still to be given back; never mail that came after it. Null when none of them is it.
     */
    @Synchronized
    fun sweep(account: ULong, message: ULong?, stood: Int = 0): Sweep? {
        var state = ""
        if (message == null) {
            val files = listOf(File(groups, account.toString()), File(before, account.toString())) + keptOf(account)
            val known = recent[account]?.toList().orEmpty().filterNotNull() + files.mapNotNull { read(it) }
            state = known.firstOrNull { stoodFor(it, stood) } ?: return null
        }
        val sweep = Sweep(account, message, state)
        val written = write(sweeps, fitSweeps((pending() + sweep).map(::sweepLine)))
        if (written && message == null && (recent[account]?.first ?: current(account)) == state) remove(account)
        return sweep
    }

    /** The swipes the core has not heard of, oldest first. */
    @Synchronized
    fun pending(): List<Sweep> =
        read(sweeps, MAX_SWEEPS_FILE).orEmpty().lines().take(MOST_SWEEPS).mapNotNull(::parseSweep)

    /** The core heard of [sweep]. */
    @Synchronized
    fun done(sweep: Sweep) {
        val rest = pending().toMutableList()
        if (!rest.remove(sweep)) return
        if (rest.isEmpty()) sweeps.delete() else write(sweeps, fitSweeps(rest.map(::sweepLine)))
    }

    /** Forgets every group and swipe, of this run and of earlier ones; true when nothing of them is left. */
    @Synchronized
    fun clear(): Boolean {
        recent.clear()
        given.clear()
        return emptyDirectory(dir)
    }

    private fun read(file: File, most: Int = MAX_STATE): String? =
        try {
            if (!file.isFile || file.length() > most) null else file.readText(Charsets.US_ASCII)
        } catch (_: IOException) {
            null
        } catch (_: SecurityException) {
            null
        }

    /** Written beside the file and moved over it, so that a crash never leaves half of one. */
    private fun write(file: File, text: String): Boolean {
        val temp = File(dir, "${UUID.randomUUID()}.tmp")
        val written = try {
            file.parentFile?.mkdirs()
            dir.mkdirs()
            temp.writeText(text, Charsets.US_ASCII)
            temp.renameTo(file)
        } catch (_: IOException) {
            false
        } catch (_: SecurityException) {
            false
        }
        if (!written) temp.delete()
        return written
    }

    private companion object {
        const val MOST_KEPT = 64
    }
}

/**
 * Gives the core back the groups the store kept and the screen still shows ([onScreen]); one nobody
 * shows is let go of. A group the core refuses (it is busy or closing) is tried again [TRIES] times,
 * and stays kept, not written over, when it is refused still.
 */
internal suspend fun restoreNoticeGroups(
    store: NoticeStore,
    onScreen: (ULong) -> Boolean,
    resume: suspend (ULong, String) -> Unit,
    wait: suspend (Long) -> Unit,
) {
    for (group in store.load()) {
        if (!onScreen(group.account)) {
            store.discard(group)
        } else if (giveBack(group.account, group.state, resume, wait)) {
            store.restored(group)
        }
    }
}

private suspend fun giveBack(
    account: ULong,
    state: String,
    resume: suspend (ULong, String) -> Unit,
    wait: suspend (Long) -> Unit,
): Boolean {
    for (attempt in 1..TRIES) {
        try {
            resume(account, state)
            return true
        } catch (_: CoreException) {
            if (attempt < TRIES) wait(RETRY_MS)
        }
    }
    return false
}

/** Tells the core the swipes the store kept; one it refuses stays for the next start. */
internal suspend fun tellSweeps(
    store: NoticeStore,
    dismiss: suspend (ULong, ULong) -> Unit,
    forget: suspend (ULong, String) -> Unit,
) {
    for (sweep in store.pending()) tellSweep(store, sweep, dismiss, forget)
}

internal suspend fun tellSweep(
    store: NoticeStore,
    sweep: Sweep,
    dismiss: suspend (ULong, ULong) -> Unit,
    forget: suspend (ULong, String) -> Unit,
) {
    try {
        if (sweep.message == null) forget(sweep.account, sweep.state) else dismiss(sweep.account, sweep.message)
        // (It stays while an older state could still come back at the next start: it is told again then.)
        if (!store.hasKept(sweep.account)) store.done(sweep)
    } catch (_: CoreException) {
        // Kept: it is told again at the next start.
    }
}

private const val TRIES = 3
private const val RETRY_MS = 1_000L
