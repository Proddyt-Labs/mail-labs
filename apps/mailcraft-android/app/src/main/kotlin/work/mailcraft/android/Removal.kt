// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import java.io.File
import java.io.FileOutputStream
import java.io.RandomAccessFile
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** What says, over a restart too, that a removal of the data on this phone has begun and is not over. */
internal interface RemovalMark {
    /** Read from the disk, never from what this run of the app believes is there. */
    val underWay: Boolean

    /** A removal begins, or one that is under way is tried again; true when that is on disk. */
    fun begin(): Boolean

    /** Nothing is left to remove, or the owner keeps what is; true when that is on disk. */
    fun end(): Boolean
}

/**
 * [RemovalMark] as one byte in [file], with how often the data was removed in the app's private
 * preferences. What was saved of a window made before the [current] removal began is not brought back.
 * (The mark is no preference: those say they have what a full disk refused.)
 */
internal class Removals(private val prefs: SharedPreferences, private val file: File) : RemovalMark {
    constructor(context: Context) :
        this(context.getSharedPreferences(FILE, Context.MODE_PRIVATE), File(context.noBackupFilesDir, FILE))

    val current: Int get() = runCatching { prefs.getInt(COUNT, 0) }.getOrDefault(0)

    /** (Anything but the whole mark is none: nothing goes before it is written.) */
    override val underWay: Boolean
        get() = runCatching { file.inputStream().use { it.read() } == UNDER_WAY }.getOrDefault(false)

    // A removal finished after a restart is the same one: the windows of this start are from after it began.
    // (The KTX `edit {}` gives no answer, and this one is needed.)
    @SuppressLint("UseKtx")
    override fun begin(): Boolean {
        val counted = prefs.edit().putInt(COUNT, if (underWay) current else current + 1).commit()
        // (A mark that stands is left alone: to write it again would empty it first.)
        val marked = underWay || runCatching {
            FileOutputStream(file).use {
                it.write(UNDER_WAY)
                it.fd.sync()
            }
        }.isSuccess
        return counted && marked
    }

    /** Written over in its place, which needs no room, and deleted: either is enough. */
    override fun end(): Boolean {
        if (!file.exists()) return true
        val over = runCatching {
            RandomAccessFile(file, "rws").use { if (it.length() > 0) it.write(OVER) }
        }.isSuccess
        return runCatching { file.delete() }.getOrDefault(false) || over
    }

    companion object {
        private const val FILE = "removals"
        private const val COUNT = "count"
        private const val UNDER_WAY = '1'.code
        private const val OVER = '0'.code

        /** Where a window keeps the count it was made at. */
        const val MADE_AT = "work.mailcraft.android.removals"
    }
}

/**
 * Whether the cache folder may be written. Closed from the moment a removal begins until it is over,
 * and for good to what was made before one: a picture that comes late is not kept after it.
 */
internal class CacheGate {
    private var closed = false

    /** No removal is under way, and none was left unfinished. */
    @get:Synchronized
    val open get() = !closed

    /** How many removals have begun; what writes remembers the one it was made at. */
    @get:Synchronized
    var removals = 0
        private set

    @Synchronized
    fun close() {
        closed = true
        removals += 1
    }

    @Synchronized
    fun reopen() {
        closed = false
    }

    /** Runs [write], which [close] waits for, or gives null: closed, or asked by what is from before a removal. */
    @Synchronized
    fun <T : Any> write(madeAt: Int = removals, write: () -> T): T? =
        if (closed || madeAt != removals) null else write()
}

/** The one gate of the app's cache folder. */
internal val cacheGate = CacheGate()

/**
 * [api], which takes no new account while a removal isn't over ([gate]): the next start finishes that
 * one, and would take an account added since with it. The owner finishes it, or keeps what is left, first.
 */
internal class AccountsAfterRemoval(
    private val api: AccountsApi,
    private val texts: Texts,
    private val gate: CacheGate = cacheGate,
) : AccountsApi by api {
    private val why get() =
        texts.t("Finish removing the data on this phone in Settings, or keep what is left, before you add an account.")

    override suspend fun signIn(email: String, keep: KeepChoice): SignInResult =
        if (gate.open) api.signIn(email, keep) else SignInResult.Failed(why)

    override suspend fun addMail(form: AddAccountState.Mail): MailResult =
        if (gate.open) api.addMail(form) else MailResult.Failed(why)
}

/**
 * A removal that was cut short is finished by [run], before a core is opened on what is left of the
 * mailbox: what it came to, or nothing when none is under way. Whatever goes wrong the app starts and says
 * so, and the next start tries again: once each.
 */
internal suspend fun finishRemoval(mark: RemovalMark, run: suspend () -> Boolean): Removal {
    if (!mark.underWay) return Removal.Idle
    val gone = try {
        run()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        false
    }
    return if (gone) Removal.Done else Removal.Failed
}

/**
 * One removal of the data on this phone. The [mark] is written before anything goes and taken away
 * last, when nothing is left: one that is cut short, whatever the step, is found at the next start
 * and run again from the top ([MailCraftApplication]), before anything else of the app.
 */
internal class RemovalRun(
    private val mark: RemovalMark,
    private val gate: CacheGate,
    /** Where the mark is written: never the main thread. */
    private val io: CoroutineDispatcher = Dispatchers.IO,
    /** Calls off a sign-in under way, so that no account is added while the rest goes. */
    private val callOff: () -> Unit = {},
    /** Takes away all the app keeps beside the mailbox ([PhoneData]); true when it is gone. */
    private val phone: suspend () -> Boolean,
) {
    /**
     * Removes the mailbox by [core] (true when it is gone), then the rest whatever that came to. Only
     * both are a removal. (A disk that won't take the mark is no reason to keep the mail; it is asked
     * again once the mail made room on it.)
     */
    suspend fun run(core: suspend () -> Boolean): Boolean {
        gate.close()
        callOff()
        val marked = withContext(io) { mark.begin() }
        val coreGone = done(core)
        if (!marked) withContext(io) { mark.begin() }
        val phoneGone = done(phone)
        return coreGone && phoneGone && over()
    }

    /** The owner was told that some of it is still here and keeps it. True when the next start removes nothing. */
    suspend fun keepTheRest(): Boolean = over()

    private suspend fun over(): Boolean = withContext(io) { mark.end() }.also { if (it) gate.reopen() }

    /** Whether [step] did its work; whatever it threw, what comes after it is still done. */
    private suspend fun done(step: suspend () -> Boolean): Boolean =
        try {
            step()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            false
        } catch (_: OutOfMemoryError) {
            false
        }
}
