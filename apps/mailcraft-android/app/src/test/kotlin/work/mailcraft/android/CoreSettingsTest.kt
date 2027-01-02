// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import java.io.File
import java.lang.reflect.Proxy
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.mailcraft_mobile.CoreException
import uniffi.mailcraft_mobile.CoreInterface
import uniffi.mailcraft_mobile.DataRemoved
import uniffi.mailcraft_mobile.NotSent

/** A core that answers nothing. */
private val none = CoreInterface::class.java.let { type ->
    Proxy.newProxyInstance(type.classLoader, arrayOf(type)) { _, method, _ -> error(method.name) } as CoreInterface
}

/** What Remove local data asks of the core, and in what order the rest goes. */
class CoreSettingsTest {
    private val log = ArrayList<String>()
    private var deletes: () -> DataRemoved = { DataRemoved.All }
    private var counts: () -> NotSent = { NotSent(1u, 2u, 3u) }

    /** A core of the three calls a removal makes; another is a mistake. */
    private val core = object : CoreInterface by none {
        override suspend fun deleteLocalData(): DataRemoved {
            log += "deleteLocalData"
            return deletes()
        }

        override suspend fun notSent(): NotSent = counts()

        override suspend fun signInsNoticeShown() {
            log += "signInsNoticeShown"
        }
    }

    private val mark = object : RemovalMark {
        override var underWay = false
        override fun begin() = true.also { underWay = true }.also { log += "begin" }
        override fun end() = true.also { underWay = false }.also { log += "end" }
    }
    private var held = setOf(1uL)
    private val holds = FirstSyncHolds(
        object : HoldStore {
            override fun load() = held
            override fun save(held: Set<ULong>) {
                this@CoreSettingsTest.held = held
            }
        },
    ) { _, _ -> }

    private val settings = CoreSettings(
        core = core,
        store = MemorySwitches(),
        dir = File("."),
        keep = { log += "keep" },
        holds = holds,
        removal = RemovalRun(mark, CacheGate(), Dispatchers.Unconfined, { log += "call off" }) { log.add("phone") },
    )

    @Test
    fun theMarkComesFirstAndGoesLastAndTheHoldsGoWithTheMail() = runBlocking {
        assertNotNull(settings.removeData())
        assertEquals(listOf("call off", "begin", "deleteLocalData", "phone", "end", "signInsNoticeShown"), log)
        assertTrue(held.isEmpty())
    }

    @Test
    fun aCoreThatFailsIsNoRemovalAndTheRestGoesAllTheSame() = runBlocking {
        for (failure in listOf(CoreException.Failed("x"), IllegalStateException())) {
            log.clear()
            deletes = { throw failure }
            assertNull(settings.removeData())
            assertEquals(listOf("call off", "begin", "deleteLocalData", "phone"), log)
            assertTrue(mark.underWay && held.isNotEmpty())
        }
        assertTrue(settings.keepTheRest())
        assertTrue(!mark.underWay)
    }

    @Test
    fun whatIsLostIsTheCoresCountOrNotKnown() = runBlocking {
        assertEquals(Unsent(messages = 1, changes = 2, onlyHere = 3), settings.notSent())
        counts = { throw CoreException.Failed("x") }
        assertNull(settings.notSent())
    }
}
