package com.abacus.core.application

import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.locks.ReentrantLock
import kotlinx.coroutines.CompletableDeferred

/**
 * Identifier of one unlocked ledger session. Every unlock mints a new id so a plan
 * prepared under an earlier session cannot commit after a lock/re-unlock cycle.
 */
data class LedgerSessionId(val value: String) {
    companion object {
        fun new(): LedgerSessionId = LedgerSessionId(UUID.randomUUID().toString())
    }
}

/**
 * Idempotent write slot permit held across an entire store write transaction.
 */
class LedgerWritePermit internal constructor(
    private val gate: LedgerAccessGate,
    val session: LedgerSessionId,
) {
    private val releaseLock = Any()
    private var released = false

    fun release() {
        val shouldRelease: Boolean
        synchronized(releaseLock) {
            shouldRelease = !released
            released = true
        }
        if (shouldRelease) {
            gate.endExclusiveWrite()
        }
    }
}

/**
 * Exclusive maintenance permit held across backup, restore, or security settings writes.
 * Acquiring a maintenance permit waits for any in-flight write permits and engages the write barrier.
 */
class LedgerMaintenancePermit internal constructor(
    private val gate: LedgerAccessGate,
    val session: LedgerSessionId,
) {
    private val releaseLock = Any()
    private var released = false

    fun release(lockLedger: Boolean = false) {
        val shouldRelease: Boolean
        synchronized(releaseLock) {
            shouldRelease = !released
            released = true
        }
        if (shouldRelease) {
            if (lockLedger) {
                gate.lock()
            } else {
                gate.disengageWriteBarrier()
            }
        }
    }
}

/**
 * Unlocked-session and lock-screen write barrier around the ledger.
 *
 * Synchronous state transitions ([unlock], [lock], [engageWriteBarrier]) wait for any in-flight
 * write permit to drain before taking effect, and announce themselves first via
 * [pendingBarrierRequests] so new writers cannot jump ahead of a pending lock/barrier request.
 * No lock is ever held across a coroutine suspension point.
 */
class LedgerAccessGate(locked: Boolean = true) {
    private val stateLock = ReentrantLock()

    private var unlocked: Boolean = !locked
    private var writeBarrier: Boolean = false
    private var sessionValue: String = if (locked) "" else UUID.randomUUID().toString()

    private var activeWriters: Int = 0
    private var pendingBarrierRequests: Int = 0
    private val writerWaiters = mutableListOf<CompletableDeferred<Unit>>()
    private val barrierWaiters = mutableListOf<CountDownLatch>()

    fun unlock(): LedgerSessionId =
        withBarrierRequest {
            unlocked = true
            writeBarrier = false
            sessionValue = UUID.randomUUID().toString()
            LedgerSessionId(sessionValue)
        }

    fun lock() {
        withBarrierRequest {
            unlocked = false
            writeBarrier = false
            sessionValue = ""
        }
    }

    fun engageWriteBarrier() {
        withBarrierRequest {
            writeBarrier = true
        }
    }

    fun disengageWriteBarrier() {
        stateLock.lock()
        try {
            writeBarrier = false
        } finally {
            stateLock.unlock()
        }
    }

    fun beginMaintenance(): LedgerMaintenancePermit =
        withBarrierRequest {
            if (!unlocked) throw LedgerCoordinatorError.DatabaseLocked
            if (writeBarrier) throw LedgerCoordinatorError.WriteBarrierActive
            writeBarrier = true
            LedgerMaintenancePermit(this, LedgerSessionId(sessionValue))
        }

    val isUnlocked: Boolean
        get() {
            stateLock.lock()
            return try {
                unlocked
            } finally {
                stateLock.unlock()
            }
        }

    val isWriteBarrierActive: Boolean
        get() {
            stateLock.lock()
            return try {
                writeBarrier
            } finally {
                stateLock.unlock()
            }
        }

    val currentSession: LedgerSessionId?
        get() {
            stateLock.lock()
            return try {
                if (unlocked) LedgerSessionId(sessionValue) else null
            } finally {
                stateLock.unlock()
            }
        }

    fun authorizeRead(): LedgerSessionId {
        stateLock.lock()
        return try {
            if (!unlocked) throw LedgerCoordinatorError.DatabaseLocked
            LedgerSessionId(sessionValue)
        } finally {
            stateLock.unlock()
        }
    }

    fun validateSession(expected: LedgerSessionId) {
        val current = authorizeRead()
        if (current != expected) {
            throw LedgerCoordinatorError.SessionExpired(expected = expected, actual = current)
        }
    }

    fun authorizePrepare(): LedgerSessionId {
        stateLock.lock()
        return try {
            if (!unlocked) throw LedgerCoordinatorError.DatabaseLocked
            if (writeBarrier) throw LedgerCoordinatorError.WriteBarrierActive
            LedgerSessionId(sessionValue)
        } finally {
            stateLock.unlock()
        }
    }

    fun authorizeWrite(): LedgerSessionId {
        stateLock.lock()
        return try {
            if (!unlocked) throw LedgerCoordinatorError.DatabaseLocked
            if (writeBarrier) throw LedgerCoordinatorError.WriteBarrierActive
            LedgerSessionId(sessionValue)
        } finally {
            stateLock.unlock()
        }
    }

    internal suspend fun beginExclusiveWrite(): LedgerWritePermit {
        while (true) {
            when (val admission = admitWriter()) {
                is WriterAdmission.Admit -> return LedgerWritePermit(this, admission.session)
                is WriterAdmission.Refuse -> throw admission.error
                WriterAdmission.Wait -> waitForBarrierRequestToSettle()
            }
        }
    }

    private fun admitWriter(): WriterAdmission {
        stateLock.lock()
        return try {
            when {
                pendingBarrierRequests > 0 -> WriterAdmission.Wait
                !unlocked -> WriterAdmission.Refuse(LedgerCoordinatorError.DatabaseLocked)
                writeBarrier -> WriterAdmission.Refuse(LedgerCoordinatorError.WriteBarrierActive)
                else -> {
                    activeWriters += 1
                    WriterAdmission.Admit(LedgerSessionId(sessionValue))
                }
            }
        } finally {
            stateLock.unlock()
        }
    }

    internal fun endExclusiveWrite() {
        val waitersToSignal: List<CountDownLatch>
        stateLock.lock()
        try {
            if (activeWriters > 0) {
                activeWriters -= 1
            }
            waitersToSignal = if (activeWriters == 0 && barrierWaiters.isNotEmpty()) {
                val copy = barrierWaiters.toList()
                barrierWaiters.clear()
                copy
            } else {
                emptyList()
            }
        } finally {
            stateLock.unlock()
        }
        for (waiter in waitersToSignal) {
            waiter.countDown()
        }
    }

    private suspend fun waitForBarrierRequestToSettle() {
        val deferred: CompletableDeferred<Unit>?
        stateLock.lock()
        deferred = try {
            if (pendingBarrierRequests > 0) {
                CompletableDeferred<Unit>().also { writerWaiters.add(it) }
            } else {
                null
            }
        } finally {
            stateLock.unlock()
        }
        deferred?.await()
    }

    private inline fun <T> withBarrierRequest(mutate: () -> T): T {
        stateLock.lock()
        pendingBarrierRequests += 1
        try {
            while (activeWriters > 0) {
                val waiter = CountDownLatch(1)
                barrierWaiters.add(waiter)
                stateLock.unlock()
                try {
                    awaitUninterruptibly(waiter)
                } finally {
                    stateLock.lock()
                }
            }
            return mutate()
        } finally {
            pendingBarrierRequests -= 1
            val writersToWake = if (pendingBarrierRequests == 0 && writerWaiters.isNotEmpty()) {
                val copy = writerWaiters.toList()
                writerWaiters.clear()
                copy
            } else {
                emptyList()
            }
            stateLock.unlock()
            for (waiter in writersToWake) {
                waiter.complete(Unit)
            }
        }
    }

    private fun awaitUninterruptibly(latch: CountDownLatch) {
        var interrupted = false
        while (true) {
            try {
                latch.await()
                break
            } catch (_: InterruptedException) {
                interrupted = true
            }
        }
        if (interrupted) {
            Thread.currentThread().interrupt()
        }
    }

    private sealed interface WriterAdmission {
        data class Admit(val session: LedgerSessionId) : WriterAdmission
        data object Wait : WriterAdmission
        data class Refuse(val error: LedgerCoordinatorError) : WriterAdmission
    }
}
