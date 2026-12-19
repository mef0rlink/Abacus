package com.abacus.data.storage

import java.io.File

/**
 * Encrypted snapshot export and restore built on SQLCipher's `sqlcipher_export`.
 */
object ConsistentExportService {
    /**
     * Exports an encrypted snapshot of [source] to [destination] protected by [destinationPassphrase].
     *
     * Note: [source] must be opened with `create = true` because SQLite `ATTACH` inherits the
     * primary connection's open flags (`CREATE_IF_NECESSARY`) to create the destination file.
     */
    fun exportEncryptedSnapshot(
        source: SqlCipherDatabase,
        destination: File,
        destinationPassphrase: ByteArray,
    ) {
        if (destination.exists()) {
            throw IllegalStateException("Export destination already exists: ${destination.name}")
        }
        if (destinationPassphrase.isEmpty()) {
            throw IllegalArgumentException("Destination passphrase must not be empty")
        }
        destination.parentFile?.mkdirs()

        val destKeyString = String(destinationPassphrase, Charsets.UTF_8)
        source.withExclusiveLock {
            val raw = source.raw
            var attached = false

            try {
                // ATTACH must execute outside any transaction.
                raw.execSQL(
                    "ATTACH DATABASE ? AS p0export KEY ?",
                    arrayOf(destination.absolutePath, destKeyString),
                )
                attached = true

                raw.beginTransactionNonExclusive()
                try {
                    raw.rawQuery("SELECT sqlcipher_export('p0export')", null).use { cursor ->
                        cursor.moveToFirst()
                    }
                    // sqlcipher_export does not copy user_version; copy it inside the same snapshot.
                    val sourceUserVersion = source.userVersion
                    raw.execSQL("PRAGMA p0export.user_version = $sourceUserVersion")
                    raw.setTransactionSuccessful()
                } finally {
                    raw.endTransaction()
                }

                // DETACH must execute after COMMIT.
                raw.execSQL("DETACH DATABASE p0export")
                attached = false
            } catch (t: Throwable) {
                if (attached) {
                    runCatching { raw.execSQL("DETACH DATABASE p0export") }
                }
                for (suffix in listOf("", "-wal", "-shm", "-journal")) {
                    File(destination.absolutePath + suffix).delete()
                }
                throw t
            }
        }
    }

    fun restoreSnapshot(
        snapshot: File,
        snapshotPassphrase: ByteArray,
        target: File,
        targetPassphrase: ByteArray,
    ) {
        if (!snapshot.exists()) {
            throw SqlCipherOpenException("Snapshot file does not exist")
        }
        // ATTACH 继承主连接的 open flags，没有 CREATE 标志就无法创建导出目标文件（SQLITE_CANTOPEN 14）。
        SqlCipherDatabase.open(
            file = snapshot,
            passphrase = snapshotPassphrase,
            create = true,
            enableWal = false,
        ).use { source ->
            exportEncryptedSnapshot(
                source = source,
                destination = target,
                destinationPassphrase = targetPassphrase,
            )
        }
    }
}
