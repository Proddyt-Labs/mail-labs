// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Remove local data: what the app itself keeps of the mail goes with it, and nothing is forgotten here. */
class PhoneDataTest {
    @get:Rule
    val tmp = TemporaryFolder()

    @Test
    fun everyKindIsTriedWhateverOneComesToAndOnlyAllGoneIsGone() = runBlocking {
        val tried = ArrayList<PhoneTrace>()
        assertTrue(PhoneData { tried.add(it) }.forgetAll())
        assertEquals(PhoneTrace.entries, tried)
        for (failing in PhoneTrace.entries) {
            tried.clear()
            assertFalse(PhoneData { tried.add(it) && it != failing }.forgetAll())
            assertEquals(PhoneTrace.entries, tried)
            tried.clear()
            val throwing = PhoneData {
                tried.add(it)
                check(it != failing)
                true
            }
            assertFalse(throwing.forgetAll())
            assertEquals(PhoneTrace.entries, tried)
        }
    }

    /**
     * Every preference file the app's sources open, and whether Remove local data empties it. One that
     * is not here yet fails this test: decide what it holds, and add it to [PhoneTrace] when it names
     * anybody the owner writes with.
     */
    private val preferenceFiles = mapOf(
        // Senders and domains; the events' numbers; the accounts' numbers ([FirstSyncHolds.removing]).
        "pictures" to true,
        "reminders" to true,
        "first_sync_holds" to true,
        // Switches and choices; that the right to notify was asked for; how often the data was removed.
        "device_settings" to false,
        "mail_list" to false,
        "reading" to false,
        "notices" to false,
        "removals" to false,
    )

    /** The source files that keep files of their own, and what takes those away. */
    private val fileKeepers = mapOf(
        // [PhoneTrace.PendingSignIn] and [PhoneTrace.NoticeGroups]; the core's own mailbox folder.
        "MailCraftApplication.kt" to "noBackupFilesDir",
        // The sign-ins ([PhoneTrace.SignIns]).
        "AndroidPlatform.kt" to "noBackupFilesDir",
        // The mark of a removal that is not over, which goes last and names nothing.
        "Removal.kt" to "noBackupFilesDir",
        // [PhoneTrace.CachedFiles].
        "OpenedFiles.kt" to "cacheDir",
        "PictureStack.kt" to "cacheDir",
        "PhoneData.kt" to "cacheDir",
    )

    private val sources = File("src/main/kotlin").walkTopDown().filter { it.extension == "kt" }.toList()

    @Test
    fun everyPreferenceFileIsAccountedFor() {
        val named = Regex("const val (?:FILE|PREFS) = \"([a-z_A-Z]+)\"")
        val opening = sources.filter { "getSharedPreferences(" in it.readText() }
        val found = opening.flatMap { file ->
            val text = file.readText()
            val names = named.findAll(text).map { it.groupValues[1] }.toList()
            assertEquals(file.name, text.split("getSharedPreferences(").size - 1, names.size)
            names
        }
        assertEquals(preferenceFiles.keys, found.toSet())
    }

    @Test
    fun everyFolderTheAppWritesInIsAccountedFor() {
        val folder = Regex("\\b(cacheDir|noBackupFilesDir|filesDir|codeCacheDir|externalCacheDir|dataDir|getDir|openFileOutput|getExternalFilesDir|getDatabasePath|createTempFile)\\b")
        val found = sources.flatMap { file -> folder.findAll(file.readText()).map { file.name to it.value } }.toSet()
        assertEquals(fileKeepers.toList().toSet(), found)
    }

    @Test
    fun theGroupsTheSwipesAndTheSignInUnderWayGo() {
        val dir = File(tmp.root, "notices")
        val store = NoticeStore(dir)
        store.save(1uL, "10.2.1,")
        store.save(1uL, "11.2.1,10.2.1,")
        store.sweep(1uL, 10uL)
        assertTrue(store.clear())
        assertTrue(dir.listFiles().isNullOrEmpty())
        assertNull(store.current(1uL))
        assertTrue(store.pending().isEmpty())
        assertTrue(store.load().isEmpty())
        assertTrue("with nothing there", NoticeStore(File(tmp.root, "none")).clear())

        val file = File(tmp.root, "pending-signin")
        val pending = PendingSignIn(file)
        pending.save("owner@example.org")
        assertTrue(pending.clear() && !file.exists())
        assertTrue(pending.clear())
        assertNull(pending.take())
    }

    @Test
    fun theCacheFolderIsEmptied() {
        val cache = tmp.newFolder("cache")
        File(cache, "pictures.cache").mkdirs()
        File(cache, "pictures.cache/abc").writeText("x")
        File(cache, "attachments/one").mkdirs()
        File(cache, "attachments/one/plan.pdf").writeText("x")
        File(cache, "loose").writeText("x")
        assertTrue(emptyDirectory(cache))
        assertTrue(cache.isDirectory)
        assertEquals(0, cache.listFiles().orEmpty().size)
    }

    private class Alarms : AlarmSink {
        val cancelled = HashSet<Long>()
        val withdrawn = HashSet<Long>()

        override fun set(alarm: ReminderAlarm, words: ReminderWords) = Unit

        override fun cancel(key: Long) {
            cancelled += key
        }

        override fun withdraw(key: Long) {
            withdrawn += key
        }
    }

    @Test
    fun everyReminderGoesSnoozedAndStartedOnesToo() = runBlocking {
        val alarms = Alarms()
        // 1 is to come, 2 was shown, 3 was snoozed after its event had started, 4 long ago.
        val store = MemoryReminderStore(
            Remembered(mapOf(1L to Long.MAX_VALUE), handled = listOf(2L, 3L), snoozed = mapOf(3L to Long.MAX_VALUE, 4L to 0L)),
        )
        ReminderScheduler(alarms, store, { 0L }, Dispatchers.Unconfined) { true }.forget()
        assertEquals(setOf(1L, 2L, 3L, 4L), alarms.cancelled)
        assertEquals(alarms.cancelled, alarms.withdrawn)
        assertEquals(Remembered(), store.remembered)
        // An alarm that comes all the same shows nothing.
        assertFalse(store.update { firing(it, 3L) })
    }

    @Test
    fun oneCutShortStillKnowsWhichRemindersAreLeftToCallOff() = runBlocking {
        val kept = Remembered(mapOf(1L to Long.MAX_VALUE, 2L to Long.MAX_VALUE))
        val store = MemoryReminderStore(kept)
        val ending = object : AlarmSink {
            override fun set(alarm: ReminderAlarm, words: ReminderWords) = Unit
            override fun cancel(key: Long) = check(key != 2L)
            override fun withdraw(key: Long) = Unit
        }
        assertTrue(runCatching { ReminderScheduler(ending, store, { 0L }, Dispatchers.Unconfined) { true }.forget() }.isFailure)
        assertEquals(kept, store.remembered)
        val alarms = Alarms()
        ReminderScheduler(alarms, store, { 0L }, Dispatchers.Unconfined) { true }.forget()
        assertEquals(setOf(1L, 2L), alarms.cancelled)
    }

    /** Everything [PhoneStores] is given, with something of the owner's in each; what is [left] of it. */
    private inner class Stores {
        val signIns = tmp.newFolder().also { File(it, "token").writeText("x") }
        val cache = tmp.newFolder().also { File(it, "picture").writeText("x") }
        val groups = tmp.newFolder()
        val notices = NoticeStore(groups).also { it.save(1uL, "10.2.1,") }
        val asked = HashSet<PhoneTrace>()
        val pictures = MemoryPicturePrefs(PicturePrefs(senders = setOf("ada@example.org")))
        val reminders = MemoryReminderStore(Remembered(mapOf(1L to Long.MAX_VALUE)))
        val signIn = File(tmp.newFolder(), "pending").also { PendingSignIn(it).save("owner@example.org") }

        val all = PhoneStores(
            PhoneFolders(signIns, cache),
            object : PhoneSystem {
                override fun cancelNotifications() {
                    asked += PhoneTrace.Notifications
                }

                override fun cancelWork() {
                    asked += PhoneTrace.QueuedWork
                }
            },
            pictures,
            notices,
            ReminderScheduler(Alarms(), reminders, { 0L }, Dispatchers.Unconfined) { true },
            PendingSignIn(signIn),
            screens = { asked += PhoneTrace.Screens },
            windows = { asked += PhoneTrace.Windows },
            io = Dispatchers.Unconfined,
        )

        fun left(): Set<PhoneTrace> = PhoneTrace.entries.filterTo(HashSet()) { trace ->
            when (trace) {
                PhoneTrace.SignIns -> File(signIns, "token").exists()
                PhoneTrace.NoticeGroups -> notices.current(1uL) != null || groups.walk().any { it.isFile }
                PhoneTrace.Reminders -> reminders.remembered != Remembered()
                PhoneTrace.PictureChoices -> pictures.load() != PicturePrefs()
                PhoneTrace.CachedFiles -> File(cache, "picture").exists()
                PhoneTrace.PendingSignIn -> signIn.exists()
                PhoneTrace.Notifications, PhoneTrace.QueuedWork, PhoneTrace.Screens, PhoneTrace.Windows -> trace !in asked
            }
        }
    }

    @Test
    fun theStoresTakeEveryKindAway() = runBlocking {
        val phone = Stores()
        assertEquals("there is something of each", PhoneTrace.entries.toSet(), phone.left())
        assertTrue(phone.all.forgetAll())
        assertEquals(emptySet<PhoneTrace>(), phone.left())
    }

    @Test
    fun theChoicesAboutPicturesGo() {
        val store = MemoryPicturePrefs(PicturePrefs(all = true, senders = setOf("ada@example.org"), domains = setOf("example.org")))
        assertTrue(store.forget())
        assertEquals(PicturePrefs(), store.load())
    }
}
