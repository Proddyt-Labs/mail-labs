// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import android.content.SharedPreferences
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Remove local data is finished whatever cuts it short, and nothing of before is written after it. */
class RemovalTest {
    @get:Rule
    val tmp = TemporaryFolder()

    /** The process ends here. */
    private class Ended : Error()

    /** What is on a phone, over the app's restarts; the process ends before step [endsAt]. */
    private class Phone : RemovalMark {
        var mailbox = true
        val traces = PhoneTrace.entries.toMutableSet()
        var endsAt = Int.MAX_VALUE
        var steps = 0
        var stuck: PhoneTrace? = null
        override var underWay = false

        /** The disk takes nothing. */
        var refuses = false

        private fun step() {
            if (steps == endsAt) throw Ended()
            steps += 1
        }

        override fun begin(): Boolean {
            step()
            if (!refuses) underWay = true
            return !refuses
        }

        override fun end(): Boolean {
            step()
            if (!refuses) underWay = false
            return !refuses
        }

        fun run() = RemovalRun(this, CacheGate(), Dispatchers.Unconfined) {
            PhoneData {
                step()
                if (it != stuck) traces -= it
                it != stuck
            }.forgetAll()
        }

        suspend fun remove() = run().run {
            step()
            mailbox = false
            true
        }
    }

    @Test
    fun aRemovalCutShortAtAnyStepIsFinishedAtTheNextStart() = runBlocking {
        val whole = Phone().apply { assertTrue(remove()) }.steps
        assertEquals("the mark, the mailbox, every trace, the mark", PhoneTrace.entries.size + 3, whole)
        for (endsAt in 0 until whole) {
            val phone = Phone().apply { this.endsAt = endsAt }
            assertTrue(runCatching { phone.remove() }.exceptionOrNull() is Ended)
            // Nothing had gone when there is no mark: the removal had not begun.
            assertEquals("step $endsAt", endsAt > 0, phone.underWay)
            if (!phone.underWay) {
                assertTrue(phone.mailbox && phone.traces.size == PhoneTrace.entries.size)
                continue
            }
            // The next start.
            phone.endsAt = Int.MAX_VALUE
            assertTrue(phone.remove())
            assertFalse("step $endsAt", phone.mailbox || phone.underWay || phone.traces.isNotEmpty())
        }
    }

    @Test
    fun whatCouldNotGoIsTriedAgainAtTheNextStartUnlessTheOwnerKeepsIt() = runBlocking {
        for (stuck in PhoneTrace.entries) {
            val phone = Phone().apply { this.stuck = stuck }
            assertFalse(phone.remove())
            assertEquals(setOf(stuck), phone.traces)
            assertTrue(phone.underWay)
            phone.refuses = true
            assertFalse(phone.run().keepTheRest())
            assertTrue("not kept while the disk still says it is removed", phone.underWay)
            phone.refuses = false
            assertTrue(phone.run().keepTheRest())
            assertFalse(phone.underWay)
        }
        // The mailbox that stays doesn't keep the rest here, nor is it a removal.
        val phone = Phone()
        assertFalse(phone.run().run { false })
        assertTrue(phone.traces.isEmpty() && phone.underWay)
    }

    @Test
    fun aPictureFromBeforeARemovalIsNotKeptAfterIt() = runBlocking {
        val gate = CacheGate()
        val dir = File(tmp.root, "pictures")
        fun cache() = PictureCache(dir, SniffingCheck, gate = gate)
        val before = cache()
        assertTrue(before.put("https://example.org/a.png", B.png))
        val phone = Phone()
        val run = RemovalRun(phone, gate, Dispatchers.Unconfined) {
            assertTrue(emptyDirectory(dir))
            // A download that ends while the rest goes, for a window of before and for a new one.
            assertFalse(before.put("https://example.org/b.png", B.png))
            assertFalse(cache().put("https://example.org/b.png", B.png))
            assertNull(gate.write { true })
            true
        }
        assertTrue(run.run { true })
        assertFalse("and after it", before.put("https://example.org/c.png", B.png))
        assertEquals(0, dir.listFiles().orEmpty().size)
        assertTrue(cache().put("https://example.org/d.png", B.png))
        assertNotNull(gate.write { true })
    }

    /** The disk was full until the mail went: a removal cut short after that is still found. */
    @Test
    fun aMarkTheDiskRefusedIsWrittenOnceTheMailMadeRoom() = runBlocking {
        val phone = Phone().apply {
            refuses = true
            stuck = PhoneTrace.CachedFiles
        }
        assertFalse(
            phone.run().run {
                phone.refuses = false
                true
            },
        )
        assertTrue(phone.underWay)
    }

    @Test
    fun whateverAStepThrowsTheOthersAreDoneAndItIsNoRemoval() = runBlocking {
        for (thrown in listOf(IllegalStateException(), java.io.IOException(), OutOfMemoryError())) {
            val phone = Phone()
            assertFalse(phone.run().run { throw thrown })
            assertTrue(phone.traces.isEmpty() && phone.underWay)
            val run = RemovalRun(phone, CacheGate(), Dispatchers.Unconfined) { throw thrown }
            assertFalse(run.run { true })
        }
    }

    @Test
    fun aStartTriesOnceToFinishAndSaysWhatCameOfIt() = runBlocking {
        val phone = Phone()
        assertEquals("nothing was begun", Removal.Idle, finishRemoval(phone) { error("not asked for") })
        phone.underWay = true
        var tries = 0
        repeat(2) {
            assertEquals(
                Removal.Failed,
                finishRemoval(phone) {
                    tries++
                    error("the phone said no")
                },
            )
        }
        assertEquals("once at each start", 2, tries)
        assertTrue(phone.underWay)
        assertEquals(Removal.Done, finishRemoval(phone) { phone.remove() })
        assertFalse(phone.underWay || phone.mailbox)
    }

    private fun removals(prefs: SharedPreferences = MemoryPreferences()) = Removals(prefs, File(tmp.root, "removals"))

    @Test
    fun theMarkIsKeptAndEveryRemovalCountsOnce() {
        val prefs = MemoryPreferences()
        val removals = removals(prefs)
        assertFalse(removals.underWay)
        assertTrue(removals.end())
        assertTrue(removals.begin())
        // (As a later start reads it.)
        assertTrue(removals(prefs).underWay)
        assertEquals(1, removals(prefs).current)
        // Finished by that start: its windows are from after the removal began, and are brought back.
        assertTrue(removals(prefs).begin())
        assertEquals(1, removals(prefs).current)
        assertTrue(removals.end())
        assertFalse(removals(prefs).underWay)
        removals.begin()
        assertEquals("a window of before the second is told from one after it", 2, removals(prefs).current)
    }

    @Test
    fun whatTheDiskRefusedIsNotSaidToBeThere() {
        val prefs = MemoryPreferences().apply { refuses = true }
        assertFalse("the count isn't on disk", removals(prefs).begin())
        assertTrue("the mark is", removals(prefs).underWay)
        prefs.refuses = false
        // The disk takes no more: the mark that stands is as good, and isn't emptied to be written again.
        val mark = File(tmp.root, "removals")
        assertTrue(mark.setWritable(false))
        assertTrue(removals(prefs).begin())
        assertTrue(removals(prefs).underWay)
        assertTrue(mark.setWritable(true))
        assertEquals(1, prefs.disk["count"])
        // A disk that takes nothing: the mark stands, and is said to.
        assumeTrue(mark.setReadOnly() && tmp.root.setReadOnly() && !File(tmp.root, "x").runCatching { createNewFile() }.getOrDefault(false))
        try {
            assertFalse(removals(prefs).end())
            assertTrue(removals(prefs).underWay)
            // It can't be deleted, but can be written over: that is enough.
            mark.setWritable(true)
            assertTrue(removals(prefs).end())
            assertFalse(removals(prefs).underWay)
        } finally {
            tmp.root.setWritable(true)
        }
    }

    @Test
    fun aMarkThatIsNotWholeRemovesNothing() {
        for (text in listOf("", "0", "x")) {
            File(tmp.root, "removals").writeText(text)
            assertFalse(removals().underWay)
        }
        File(tmp.root, "removals").delete()
        File(tmp.root, "removals").mkdirs()
        assertFalse(removals().begin())
        assertFalse(removals().underWay)
    }

    /** The next start would take a new account with what it finishes: none is added before that is over. */
    @Test
    fun noAccountIsAddedWhileARemovalIsNotOver() = runBlocking {
        val gate = CacheGate()
        val api = object : NoMailApi() {
            override suspend fun addMail(form: AddAccountState.Mail): MailResult = MailResult.Ready(9uL)
            override suspend fun signIn(email: String, keep: KeepChoice): SignInResult = SignInResult.SignedIn(9uL, email, "")
            override suspend fun grant(account: ULong, permission: PermissionKind): GrantResult = GrantResult.Granted
            override suspend fun status(account: ULong, permission: PermissionKind) = PermissionStatus.Unknown
            override suspend fun remove(account: ULong) = true
            override fun approvalLink(email: String): String? = null
            override fun cancel() = Unit
        }
        val accounts = AccountsAfterRemoval(api, EnglishTexts, gate)
        suspend fun adds() = listOf(
            accounts.signIn("ada@example.org", KeepChoice()) is SignInResult.SignedIn,
            accounts.addMail(AddAccountState.Mail("ada@example.org")) is MailResult.Ready,
        )
        assertEquals(listOf(true, true), adds())
        val phone = Phone().apply { stuck = PhoneTrace.SignIns }
        val during = ArrayList<Boolean>()
        val run = RemovalRun(phone, gate, Dispatchers.Unconfined) {
            during += adds()
            false
        }
        assertFalse(run.run { true })
        assertEquals(listOf(false, false), during)
        assertEquals(listOf(false, false), adds())
        phone.refuses = true
        assertFalse(run.keepTheRest())
        assertEquals(listOf(false, false), adds())
        phone.refuses = false
        assertTrue(run.keepTheRest())
        assertEquals(listOf(true, true), adds())
    }

    @Test
    fun onlyTheWindowsOfBeforeAreEndedAtAStart() {
        assertTrue(endsAtStart(7, running = false, live = setOf(8)))
        assertFalse("one that is being made", endsAtStart(7, running = true, live = emptySet()))
        assertFalse(endsAtStart(8, running = false, live = setOf(8)))
    }

    /** Preferences as Android keeps them: a change is in memory whether or not the [disk] took it ([refuses]: it doesn't). */
    private class MemoryPreferences : SharedPreferences {
        private val kept = HashMap<String, Any?>()
        val disk = HashMap<String, Any?>()
        var refuses = false

        override fun getAll(): Map<String, *> = kept
        override fun getString(key: String, other: String?) = kept[key] as String? ?: other

        @Suppress("UNCHECKED_CAST")
        override fun getStringSet(key: String, other: Set<String>?) = kept[key] as Set<String>? ?: other
        override fun getInt(key: String, other: Int) = kept[key] as Int? ?: other
        override fun getLong(key: String, other: Long) = kept[key] as Long? ?: other
        override fun getFloat(key: String, other: Float) = kept[key] as Float? ?: other
        override fun getBoolean(key: String, other: Boolean) = kept[key] as Boolean? ?: other
        override fun contains(key: String) = key in kept
        override fun registerOnSharedPreferenceChangeListener(l: SharedPreferences.OnSharedPreferenceChangeListener?) = Unit
        override fun unregisterOnSharedPreferenceChangeListener(l: SharedPreferences.OnSharedPreferenceChangeListener?) = Unit

        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            private val next = HashMap(kept)

            private fun with(change: () -> Unit) = apply { change() }
            override fun putString(key: String, value: String?) = with { next[key] = value }
            override fun putStringSet(key: String, values: Set<String>?) = with { next[key] = values }
            override fun putInt(key: String, value: Int) = with { next[key] = value }
            override fun putLong(key: String, value: Long) = with { next[key] = value }
            override fun putFloat(key: String, value: Float) = with { next[key] = value }
            override fun putBoolean(key: String, value: Boolean) = with { next[key] = value }
            override fun remove(key: String) = with { next.remove(key) }
            override fun clear() = with { next.clear() }

            override fun commit(): Boolean {
                kept.clear()
                kept.putAll(next)
                if (!refuses) {
                    disk.clear()
                    disk.putAll(kept)
                }
                return !refuses
            }

            override fun apply() {
                commit()
            }
        }
    }
}
