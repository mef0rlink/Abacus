package com.abacus.core.domain

import java.time.Instant

/**
 * Category name frozen onto a transaction at write time.
 * Renaming a category definition never mutates historical snapshots.
 */
data class CategorySnapshot(
    val categoryId: String?,
    val name: String?,
) {
    val displayName: String
        get() = name ?: UNCATEGORIZED_NAME

    companion object {
        const val UNCATEGORIZED_NAME: String = "未分类"
        val UNCATEGORIZED = CategorySnapshot(categoryId = null, name = null)
    }
}

/**
 * User-configurable or preset category definition. Supports soft deletion while preserving
 * historical transaction snapshots.
 */
data class CategoryDefinition(
    val id: String,
    val name: String,
    val icon: String? = null,
    val deletedAt: Instant? = null,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("category.id")
        }
        if (name.isBlank()) {
            throw LedgerInputViolation.EmptyName("category.name")
        }
    }

    /**
     * Freezes the current category id and name into a transaction snapshot.
     * The icon is deliberately excluded from history snapshots.
     */
    fun snapshot(): CategorySnapshot = CategorySnapshot(categoryId = id, name = name)

    val isDeleted: Boolean
        get() = deletedAt != null
}
