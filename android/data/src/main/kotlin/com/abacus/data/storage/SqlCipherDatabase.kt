package com.abacus.data.storage

import android.database.Cursor
import android.database.sqlite.SQLiteException
import com.abacus.data.crypto.wipe
import java.io.Closeable
import java.io.File
import java.util.concurrent.locks.ReentrantReadWriteLock
import net.zetetic.database.DatabaseErrorHandler
import net.zetetic.database.sqlcipher.SQLiteConnection
import net.zetetic.database.sqlcipher.SQLiteDatabase
import net.zetetic.database.sqlcipher.SQLiteDatabaseHook

/**
 * Raised when opening or verifying a SQLCipher database fails (e.g., wrong passphrase or invalid file).
 */
class SqlCipherOpenException(
    message: String,
    cause: Throwable? = null,
) : RuntimeException(message, cause)

/**
 * Custom [DatabaseErrorHandler] that deliberately avoids [net.zetetic.database.DefaultDatabaseErrorHandler]'s
 * behavior of deleting database files upon corruption/wrong-key errors, and logs nothing sensitive.
 */
internal object NonDestructiveErrorHandler : DatabaseErrorHandler {
    override fun onCorruption(dbObj: SQLiteDatabase, exception: SQLiteException) {
        // Intentionally no-op: never delete encrypted database files or log path/secrets.
    }
}

/**
 * Minimal P0 SQLCipher database probe wrapper.
 * Owns a defensive copy of the opening passphrase until [close] is called.
 */
class SqlCipherDatabase private constructor(
    internal val raw: SQLiteDatabase,
    private val keyCopy: ByteArray,
) : Closeable {
    private val closeLock = ReentrantReadWriteLock()

    val isOpen: Boolean
        get() = raw.isOpen

    fun cipherVersion(): String {
        val version = query("PRAGMA cipher_version") { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
        if (version.isNullOrBlank()) {
            throw IllegalStateException("SQLCipher PRAGMA cipher_version returned empty")
        }
        return version
    }

    fun cipherProvider(): String? = query("PRAGMA cipher_provider") { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0) else null
    }

    fun journalMode(): String? = query("PRAGMA journal_mode") { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0) else null
    }

    fun tempStore(): Int = query("PRAGMA temp_store") { cursor ->
        if (cursor.moveToFirst()) cursor.getInt(0) else -1
    }

    fun foreignKeys(): Int = query("PRAGMA foreign_keys") { cursor ->
        if (cursor.moveToFirst()) cursor.getInt(0) else -1
    }

    fun busyTimeout(): Int = query("PRAGMA busy_timeout") { cursor ->
        if (cursor.moveToFirst()) cursor.getInt(0) else -1
    }

    var userVersion: Int
        get() = query("PRAGMA user_version") { cursor ->
            if (cursor.moveToFirst()) cursor.getInt(0) else 0
        }
        set(value) {
            execute("PRAGMA user_version = $value")
        }

    fun execute(sql: String, args: Array<out Any?> = emptyArray()) {
        closeLock.readLock().lock()
        try {
            ensureOpen()
            if (args.isEmpty()) {
                raw.execSQL(sql)
            } else {
                raw.execSQL(sql, args)
            }
        } finally {
            closeLock.readLock().unlock()
        }
    }

    fun executeUpdate(sql: String, args: Array<out Any?> = emptyArray()): Int {
        closeLock.readLock().lock()
        return try {
            ensureOpen()
            raw.compileStatement(sql).use { stmt ->
                args.forEachIndexed { index, value ->
                    val bindIndex = index + 1
                    when (value) {
                        null -> stmt.bindNull(bindIndex)
                        is String -> stmt.bindString(bindIndex, value)
                        is Int -> stmt.bindLong(bindIndex, value.toLong())
                        is Long -> stmt.bindLong(bindIndex, value)
                        is Short -> stmt.bindLong(bindIndex, value.toLong())
                        is Byte -> stmt.bindLong(bindIndex, value.toLong())
                        is Float -> stmt.bindDouble(bindIndex, value.toDouble())
                        is Double -> stmt.bindDouble(bindIndex, value)
                        is ByteArray -> stmt.bindBlob(bindIndex, value)
                        is Boolean -> stmt.bindLong(bindIndex, if (value) 1L else 0L)
                        else -> throw IllegalArgumentException("Unsupported SQL bind argument type: ${value::class.java.name}")
                    }
                }
                stmt.executeUpdateDelete()
            }
        } finally {
            closeLock.readLock().unlock()
        }
    }

    fun <T> query(sql: String, args: Array<String>? = null, mapper: (Cursor) -> T): T {
        closeLock.readLock().lock()
        return try {
            ensureOpen()
            raw.rawQuery(sql, args).use(mapper)
        } finally {
            closeLock.readLock().unlock()
        }
    }

    fun queryStrings(sql: String, args: Array<String>? = null): List<String> =
        query(sql, args) { cursor ->
            val out = mutableListOf<String>()
            while (cursor.moveToNext()) {
                if (!cursor.isNull(0)) {
                    out += cursor.getString(0)
                }
            }
            out
        }

    fun queryScalarInt(sql: String, args: Array<String>? = null): Int? =
        query(sql, args) { cursor ->
            if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getInt(0) else null
        }

    internal fun <T> withExclusiveLock(block: () -> T): T {
        closeLock.writeLock().lock()
        return try {
            ensureOpen()
            block()
        } finally {
            closeLock.writeLock().unlock()
        }
    }

    fun rawSchemaStatements(): List<String> = query(
        "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name",
    ) { cursor ->
        val statements = mutableListOf<String>()
        while (cursor.moveToNext()) {
            statements += cursor.getString(0)
        }
        statements
    }

    fun <T> readConsistent(block: SqlCipherDatabase.() -> T): T {
        closeLock.readLock().lock()
        return try {
            ensureOpen()
            if (raw.inTransaction()) {
                block()
            } else {
                raw.beginTransactionReadOnly()
                try {
                    val result = block()
                    raw.setTransactionSuccessful()
                    result
                } finally {
                    raw.endTransaction()
                }
            }
        } finally {
            closeLock.readLock().unlock()
        }
    }

    fun <T> immediateTransaction(block: SqlCipherDatabase.() -> T): T {
        closeLock.writeLock().lock()
        return try {
            ensureOpen()
            raw.beginTransactionNonExclusive()
            try {
                val result = block()
                raw.setTransactionSuccessful()
                result
            } finally {
                raw.endTransaction()
            }
        } finally {
            closeLock.writeLock().unlock()
        }
    }

    fun schemaStatements(): List<String> = query(
        "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
    ) { cursor ->
        val statements = mutableListOf<String>()
        while (cursor.moveToNext()) {
            statements += cursor.getString(0)
        }
        statements.sorted()
    }

    private fun ensureOpen() {
        check(raw.isOpen) { "SqlCipherDatabase is closed" }
    }

    override fun close() {
        closeLock.writeLock().lock()
        try {
            if (raw.isOpen) {
                raw.close()
            }
        } finally {
            keyCopy.wipe()
            closeLock.writeLock().unlock()
        }
    }

    companion object {
        private val loadLock = Any()

        @Volatile
        private var nativeLoaded = false

        fun ensureNativeLoaded() {
            if (!nativeLoaded) {
                synchronized(loadLock) {
                    if (!nativeLoaded) {
                        System.loadLibrary("sqlcipher")
                        nativeLoaded = true
                    }
                }
            }
        }

        fun open(
            file: File,
            passphrase: ByteArray,
            create: Boolean = true,
            enableWal: Boolean = true,
            readOnly: Boolean = false,
        ): SqlCipherDatabase {
            if (passphrase.isEmpty()) {
                throw SqlCipherOpenException("Passphrase must not be empty")
            }
            if (create && !readOnly) {
                file.parentFile?.mkdirs()
            } else if (!file.exists()) {
                throw SqlCipherOpenException("Database file does not exist")
            }

            ensureNativeLoaded()

            val keyCopy = passphrase.copyOf()
            var flags = if (readOnly) SQLiteDatabase.OPEN_READONLY else SQLiteDatabase.OPEN_READWRITE
            if (create && !readOnly) {
                flags = flags or SQLiteDatabase.CREATE_IF_NECESSARY
            }
            if (enableWal && !readOnly) {
                flags = flags or SQLiteDatabase.ENABLE_WRITE_AHEAD_LOGGING
            }

            val hook = object : SQLiteDatabaseHook {
                override fun preKey(connection: SQLiteConnection) = Unit

                override fun postKey(connection: SQLiteConnection) {
                    // Keep transient pages and sorting out of plaintext temp files.
                    connection.execute("PRAGMA temp_store = MEMORY", null, null)
                    connection.executeForLong("PRAGMA busy_timeout = 5000", null, null)
                }
            }

            var db: SQLiteDatabase? = null
            try {
                db = SQLiteDatabase.openDatabase(
                    file.absolutePath,
                    keyCopy,
                    null,
                    flags,
                    NonDestructiveErrorHandler,
                    hook,
                )
                db.setForeignKeyConstraintsEnabled(true)
                // Force first-page read so wrong key or non-encrypted file fails immediately at open time.
                db.rawQuery("SELECT count(*) FROM sqlite_master", null).use { cursor ->
                    cursor.moveToFirst()
                }
                return SqlCipherDatabase(db, keyCopy)
            } catch (t: Throwable) {
                runCatching {
                    if (db?.isOpen == true) {
                        db.close()
                    }
                }
                keyCopy.wipe()
                throw SqlCipherOpenException("wrong key or not a database", t)
            }
        }
    }
}
