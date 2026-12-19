package com.abacus.data.storage

class LedgerDataCorruptException(
    message: String,
    cause: Throwable? = null,
) : RuntimeException(message, cause)

class UnsupportedSchemaVersionException(
    val foundVersion: Int,
    val supportedVersion: Int,
) : RuntimeException("Unsupported ledger schema version $foundVersion (supported <= $supportedVersion)")
