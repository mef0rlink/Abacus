package com.abacus.core.domain

import kotlinx.serialization.Serializable

/**
 * Monotonically increasing ledger write revision used for optimistic concurrency control (`STALE_PLAN`).
 */
@Serializable
data class LedgerRevision(val value: Long) : Comparable<LedgerRevision> {
    override fun compareTo(other: LedgerRevision): Int = value.compareTo(other.value)

    fun next(): LedgerRevision = LedgerRevision(Math.addExact(value, 1L))

    companion object {
        val INITIAL = LedgerRevision(0L)
    }
}
