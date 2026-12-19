package com.abacus.core.application

import java.time.OffsetDateTime
import kotlinx.serialization.Serializable

/**
 * Android adaptive layout viewport size (in dp) for deterministic UI verification.
 */
@Serializable
data class ViewportDp(
    val name: String,
    val widthDp: Int,
    val heightDp: Int,
)

/**
 * Minimal deterministic demo transaction entry used by the P0 fixture contract.
 */
@Serializable
data class DemoTransaction(
    val id: String,
    val kind: String,
    val amountCents: Long,
    val occurredAt: String,
    val category: String? = null,
    val note: String? = null,
) {
    init {
        require(kind in ALLOWED_KINDS) { "Invalid demo transaction kind: $kind" }
    }

    companion object {
        val ALLOWED_KINDS = setOf("expense", "income", "refund")
    }
}

/**
 * Minimal deterministic demo budget entry used by the P0 fixture contract.
 */
@Serializable
data class DemoBudget(
    val id: String,
    val name: String,
    val amountCents: Long,
    val startDate: String,
    val endDate: String,
)

/**
 * Complete deterministic P0 fixture contract document.
 */
@Serializable
data class FixtureDocument(
    val schemaVersion: Int,
    val fixedClock: String,
    val timeZone: String,
    val locale: String,
    val currency: String,
    val viewports: List<ViewportDp>,
    val transactions: List<DemoTransaction>,
    val budgets: List<DemoBudget>,
)

/**
 * Canonical P0 deterministic fixture contract.
 * Frozen dimensions: fixed clock, Asia/Shanghai, zh-Hans, CNY, fixed demo data, and Android viewports.
 */
object FixtureContract {
    const val SCHEMA_VERSION: Int = 1
    const val FIXED_CLOCK: String = "2026-09-22T12:00:00+08:00"
    const val TIME_ZONE: String = "Asia/Shanghai"
    const val LOCALE: String = "zh-Hans"
    const val CURRENCY: String = "CNY"

    val viewports: List<ViewportDp> = listOf(
        ViewportDp(name = "phone-portrait", widthDp = 411, heightDp = 914),
        ViewportDp(name = "phone-compact", widthDp = 360, heightDp = 640),
        ViewportDp(name = "tablet-landscape", widthDp = 1280, heightDp = 800),
    )

    val transactions: List<DemoTransaction> = listOf(
        DemoTransaction(
            id = "txn-demo-0001",
            kind = "expense",
            amountCents = 3_800L,
            occurredAt = "2026-09-22T12:30:00+08:00",
            category = "餐饮",
            note = "工作日午餐",
        ),
        DemoTransaction(
            id = "txn-demo-0002",
            kind = "expense",
            amountCents = 12_000L,
            occurredAt = "2026-09-21T09:15:00+08:00",
            category = "交通",
            note = "地铁月票",
        ),
        DemoTransaction(
            id = "txn-demo-0003",
            kind = "income",
            amountCents = 1_000_000L,
            occurredAt = "2026-09-01T10:00:00+08:00",
            category = null,
            note = "九月工资",
        ),
        DemoTransaction(
            id = "txn-demo-0004",
            kind = "refund",
            amountCents = 1_000L,
            occurredAt = "2026-09-15T14:00:00+08:00",
            category = "购物",
            note = "退货",
        ),
    )

    val budgets: List<DemoBudget> = listOf(
        DemoBudget(
            id = "budget-demo-0001",
            name = "长期日常预算",
            amountCents = 800_000L,
            startDate = "2026-08-27",
            endDate = "2027-01-08",
        ),
        DemoBudget(
            id = "budget-demo-0002",
            name = "餐饮预算",
            amountCents = 300_000L,
            startDate = "2026-09-01",
            endDate = "2026-09-30",
        ),
    )

    val document: FixtureDocument = FixtureDocument(
        schemaVersion = SCHEMA_VERSION,
        fixedClock = FIXED_CLOCK,
        timeZone = TIME_ZONE,
        locale = LOCALE,
        currency = CURRENCY,
        viewports = viewports,
        transactions = transactions,
        budgets = budgets,
    )

    fun fixedClock(): LedgerClock = FixedLedgerClock(OffsetDateTime.parse(FIXED_CLOCK).toInstant())
}
