// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.mailcraft_mobile.CoreException

/** What the app keeps of its new-mail groups, and of the sweeps not yet told to the core (#3401). */
class NoticeStoreTest {
    @get:Rule
    val folder = TemporaryFolder()

    private fun store(): NoticeStore = NoticeStore(File(folder.root, "notices"))

    @Test
    fun aStateIsKeptAndReadBackByAnotherRun() {
        store().save(3uL, "5.1.1,6.1.0,")
        assertEquals(listOf(3uL to "5.1.1,6.1.0,"), store().load().map { it.account to it.state })
    }

    @Test
    fun aMissingOrDamagedFileIsNothing() {
        assertEquals(emptyList<Kept>(), store().load())
        val dir = File(folder.root, "notices/groups").apply { mkdirs() }
        File(dir, "3").writeText("not a state\nM 3 4")
        File(dir, "4").writeBytes(ByteArray(10) { 0xFF.toByte() })
        File(dir, "x").writeText("1.1.1,")
        File(dir, "5").writeText("")
        assertEquals(emptyList<Kept>(), store().load())
        // (The sweeps file written larger than it may be read is nothing too.)
        File(folder.root, "notices/sweeps").writeText("junk\nM x y\nG 3\n\u0000\nM 3 -4\n")
        assertEquals(emptyList<Sweep>(), store().pending())
    }

    @Test
    fun aStateTooLongOrWithOtherTextIsRefused() {
        val s = store()
        assertFalse(s.save(3uL, "1.1.1,".repeat(100_000)))
        assertFalse(s.save(3uL, "1.1.1,\nM 3 4"))
        assertTrue(s.load().isEmpty())
    }

    @Test
    fun aGroupGivenUpIsGoneWithItsOlderState() {
        val s = store()
        s.save(3uL, "5.1.1,")
        s.save(3uL, "5.1.1,6.1.1,")
        s.remove(3uL)
        assertNull(store().current(3uL))
        assertNull(s.sweep(3uL, null, stateMark("5.1.1,")))
    }

    @Test
    fun aGroupNotYetGivenBackIsKeptBesideTheNewOneAndACancellationLeavesIt() {
        File(folder.root, "notices/groups").apply { mkdirs() }
        File(folder.root, "notices/groups/3").writeText("5.1.1,6.1.1,")
        val s = store()
        val kept = s.load()
        assertEquals(listOf(3uL to "5.1.1,6.1.1,"), kept.map { it.account to it.state })
        // New mail is written and shown at once; the cancellation of the new group takes only the new one.
        assertTrue(s.save(3uL, "9.1.1,"))
        s.remove(3uL)
        assertNull(s.current(3uL))
        assertTrue(s.save(3uL, "9.1.1,"))
        // Another start before it was given back: both come back, and the core merges them.
        val next = store().load().map { it.state }.sorted()
        assertEquals(listOf("5.1.1,6.1.1,", "9.1.1,"), next)
        s.discard(kept[0])
        assertEquals(listOf("9.1.1,"), store().load().map { it.state })
    }

    @Test
    fun aLateSwipeOfAnOlderSummarySweepsExactlyWhatItStoodFor() {
        val s = store()
        s.save(3uL, "5.1.1,")
        val old = stateMark("5.1.1,")
        s.save(3uL, "5.1.1,6.1.1,")
        // The older summary is swiped before the newer one is shown: only its own message is swept.
        val sweep = s.sweep(3uL, null, old)
        assertEquals(Sweep(3uL, null, "5.1.1,"), sweep)
        assertEquals("5.1.1,6.1.1,", s.current(3uL))
        // The newer one still sweeps all it stood for; a state never shown sweeps nothing.
        assertEquals(Sweep(3uL, null, "5.1.1,6.1.1,"), s.sweep(3uL, null, stateMark("5.1.1,6.1.1,")))
        assertNull(s.current(3uL))
        s.save(3uL, "7.1.1,")
        assertNull(s.sweep(3uL, null, stateMark("8.1.1,")))
        assertEquals("7.1.1,", s.current(3uL))
    }

    @Test
    fun theSweepsWaitingAreFewAndTheOldestGoFirst() {
        val s = store()
        repeat(1_000) { s.sweep(3uL, it.toULong()) }
        val kept = store().pending()
        assertEquals(512, kept.size)
        assertEquals(488uL, kept.first().message)
        assertEquals(999uL, kept.last().message)
    }

    @Test
    fun theSweepsWaitingNeverOutgrowWhatIsReadBack() {
        val s = store()
        val big = "1.1.1,".repeat(40_000)
        for (account in 1uL..30uL) {
            s.save(account, big)
            s.sweep(account, null, stateMark(big))
        }
        val kept = store().pending()
        assertTrue(File(folder.root, "notices/sweeps").length() <= 4L * 1024 * 1024)
        assertTrue(kept.isNotEmpty())
        assertEquals(30uL, kept.last().account)
    }

    @Test
    fun groupsAreGivenBackOnlyWhileOnTheScreenAndRetriedWhenRefused() = runBlocking {
        val s = store()
        s.save(3uL, "5.1.1,")
        s.save(4uL, "6.1.1,")
        val tried = mutableListOf<Pair<ULong, String>>()
        var refused = 2
        val waits = mutableListOf<Long>()
        restoreNoticeGroups(
            store = s,
            onScreen = { it == 3uL },
            resume = { account, state ->
                tried += account to state
                if (refused-- > 0) throw CoreException.Failed("busy")
            },
            wait = { waits += it },
        )
        assertEquals(listOf(3uL to "5.1.1,", 3uL to "5.1.1,", 3uL to "5.1.1,"), tried)
        assertEquals(2, waits.size)
        // The one nobody shows is gone; the one given back stays until a newer state of it is kept.
        assertEquals(listOf(3uL), store().load().map { it.account })
    }

    @Test
    fun aRefusedGroupStaysKeptForTheNextStartAndTheNewOneIsWritten() = runBlocking {
        store().save(3uL, "5.1.1,")
        val again = store()
        restoreNoticeGroups(again, { true }, { _, _ -> throw CoreException.Failed("closing") }, {})
        assertTrue(again.save(3uL, "9.1.1,"))
        assertEquals(listOf("5.1.1,", "9.1.1,"), store().load().map { it.state }.sorted())
    }

    @Test
    fun sweepsWaitingAreToldAfterTheGroupsAreGivenBack() = runBlocking {
        val s = store()
        s.save(3uL, "5.1.1,6.1.1,")
        s.sweep(3uL, 6uL)
        s.save(4uL, "7.1.1,")
        s.sweep(4uL, null, stateMark("7.1.1,"))
        val told = mutableListOf<String>()
        val again = store()
        restoreNoticeGroups(again, { true }, { a, st -> told += "resume $a $st" }, {})
        tellSweeps(again, dismiss = { a, m -> told += "dismiss $a $m" }, forget = { a, st -> told += "forget $a $st" })
        assertEquals(listOf("resume 3 5.1.1,6.1.1,", "dismiss 3 6", "forget 4 7.1.1,"), told)
        // Until a newer state of its group is written, the next start would bring message 6 back: it is told again.
        assertEquals(listOf(Sweep(3uL, 6uL, "")), store().pending())
        again.save(3uL, "5.1.1,")
        tellSweeps(again, dismiss = { _, _ -> }, forget = { _, _ -> })
        assertTrue(store().pending().isEmpty())
    }

    @Test
    fun aSweepStaysPendingWhileItsGroupIsNotGivenBack() = runBlocking {
        val s = store()
        s.save(3uL, "5.1.1,6.1.1,")
        s.sweep(3uL, 6uL)
        val again = store()
        restoreNoticeGroups(again, { true }, { _, _ -> throw CoreException.Failed("closing") }, {})
        tellSweeps(again, dismiss = { _, _ -> }, forget = { _, _ -> })
        assertEquals(1, store().pending().size)
        // Given back at the next start, and its newer state written, it is told and done.
        val next = store()
        restoreNoticeGroups(next, { true }, { a, _ -> next.save(a, "5.1.1,") }, {})
        tellSweeps(next, dismiss = { _, _ -> }, forget = { _, _ -> })
        assertTrue(store().pending().isEmpty())
    }

    @Test
    fun aSweptMessageIsKeptUntilTheCoreHasHeard() {
        val s = store()
        s.save(3uL, "5.1.1,6.1.1,")
        val sweep = s.sweep(3uL, 6uL)
        assertEquals(Sweep(3uL, 6uL, ""), sweep)
        assertEquals(listOf(sweep), store().pending())
        s.done(requireNotNull(sweep))
        assertTrue(store().pending().isEmpty())
    }

    @Test
    fun aSweptSummaryKeepsWhatItStoodForAndTheGroupIsTakenAway() {
        val s = store()
        s.save(3uL, "5.1.1,6.1.1,")
        val sweep = s.sweep(3uL, null, stateMark("5.1.1,6.1.1,"))
        assertEquals(Sweep(3uL, null, "5.1.1,6.1.1,"), sweep)
        assertNull(store().current(3uL))
        assertEquals(listOf(sweep), store().pending())
        // Nothing kept, nothing to sweep.
        assertNull(s.sweep(4uL, null))
    }

    @Test
    fun aSweepTheCoreRefusedStaysForTheNextStart() = runBlocking {
        val s = store()
        s.save(3uL, "5.1.1,")
        s.sweep(3uL, 5uL)
        tellSweeps(s, dismiss = { _, _ -> throw CoreException.Failed("closing") }, forget = { _, _ -> })
        assertEquals(1, store().pending().size)
    }

    @Test
    fun aGroupThatCannotBeMovedAsideIsLeftWhereItIsAndOnlyAStrangeFileGoes() {
        File(folder.root, "notices").mkdirs()
        File(folder.root, "notices/kept").writeText("in the way")
        File(folder.root, "notices/groups").mkdirs()
        File(folder.root, "notices/groups/3").writeText("5.1.1,")
        File(folder.root, "notices/groups/x").writeText("5.1.1,")
        assertTrue(store().load().isEmpty())
        assertEquals("5.1.1,", store().current(3uL))
        assertFalse(File(folder.root, "notices/groups/x").exists())
    }

    @Test
    fun aGroupGivenBackIsKeptUntilANewerStateIsWrittenOrItIsGone() = runBlocking {
        val kept = File(folder.root, "notices/kept")
        store().save(3uL, "5.1.1,")
        store().save(4uL, "6.1.1,")
        val s = store()
        restoreNoticeGroups(s, { true }, { _, _ -> }, {})
        // Given back, not yet replaced: a process that ends now still finds both at the next start.
        assertEquals(2, kept.listFiles().orEmpty().size)
        assertTrue(s.hasKept(3uL))
        s.save(3uL, "5.1.1,7.1.1,")
        assertFalse(s.hasKept(3uL))
        assertEquals(1, kept.listFiles().orEmpty().size)
        s.remove(4uL)
        assertEquals(0, kept.listFiles().orEmpty().size)
    }

    @Test
    fun aNewerStateWrittenWhileItsGroupIsGivenBackIsTheOnlyOneLeft() = runBlocking {
        store().save(3uL, "5.1.1,6.1.1,")
        val s = store()
        // (The core's new state arrives before the call that gave the group back returns.)
        restoreNoticeGroups(s, { true }, { a, _ -> s.save(a, "5.1.1,") }, {})
        assertEquals(listOf("5.1.1,"), store().load().map { it.state })
    }

    @Test
    fun aSavedStateIsNotWrittenOverAGroupNotYetGivenBack() = runBlocking {
        val kept = File(folder.root, "notices/kept")
        store().save(3uL, "5.1.1,")
        val s = store()
        restoreNoticeGroups(s, { true }, { _, _ -> throw CoreException.Failed("closing") }, {})
        s.save(3uL, "9.1.1,")
        s.remove(3uL)
        assertEquals(1, kept.listFiles().orEmpty().size)
        assertTrue(s.hasKept(3uL))
    }

    @Test
    fun aFailedWriteOfTheStateBeforeCostsNothingWhileTheProcessLives() {
        File(folder.root, "notices").mkdirs()
        File(folder.root, "notices/before").writeText("in the way")
        val s = store()
        s.save(3uL, "5.1.1,")
        s.save(3uL, "5.1.1,6.1.1,")
        assertEquals(Sweep(3uL, null, "5.1.1,"), s.sweep(3uL, null, stateMark("5.1.1,")))
        assertEquals("5.1.1,6.1.1,", s.current(3uL))
    }

    @Test
    fun aFailedWriteOfTheStateStillLetsItsSummaryBeSwiped() {
        File(folder.root, "notices").mkdirs()
        File(folder.root, "notices/groups").writeText("in the way")
        val s = store()
        assertFalse(s.save(3uL, "5.1.1,"))
        assertEquals(Sweep(3uL, null, "5.1.1,"), s.sweep(3uL, null, stateMark("5.1.1,")))
        assertNull(s.sweep(3uL, null, stateMark("5.1.1,")))
    }
}
