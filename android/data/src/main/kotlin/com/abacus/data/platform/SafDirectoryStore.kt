package com.abacus.data.platform

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import com.abacus.core.application.SecurityServiceException
import com.abacus.data.storage.BackupRetention
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream

/**
 * Storage Access Framework (SAF) directory & document helper built strictly on
 * platform `ContentResolver` and `DocumentsContract` (zero extra dependencies).
 */
class SafDirectoryStore(
    private val context: Context,
) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val resolver: ContentResolver
        get() = context.contentResolver

    fun persistTreeUri(treeUri: Uri) {
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        try {
            resolver.takePersistableUriPermission(treeUri, flags)
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE, cause = t)
        }
        prefs.edit().putString(KEY_TREE_URI, treeUri.toString()).apply()
    }

    fun clearTreeUri() {
        prefs.edit().remove(KEY_TREE_URI).apply()
    }

    fun authorizedTreeUri(): Uri? {
        val raw = prefs.getString(KEY_TREE_URI, null) ?: return null
        val uri = runCatching { Uri.parse(raw) }.getOrNull() ?: return null
        val persisted = resolver.persistedUriPermissions.firstOrNull { it.uri == uri } ?: return null
        if (!persisted.isReadPermission || !persisted.isWritePermission) return null
        return uri
    }

    fun directoryDisplayName(): String? {
        val treeUri = authorizedTreeUri() ?: return null
        val docId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull() ?: return null
        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
        return runCatching {
            resolver.query(
                docUri,
                arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0) else null
            }
        }.getOrNull() ?: treeUri.lastPathSegment
    }

    fun writeBackupFile(fileName: String, sourceFile: File) {
        val treeUri = authorizedTreeUri()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
        val parentDocId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
        val parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDocId)

        val createdUri = try {
            DocumentsContract.createDocument(
                resolver,
                parentDocUri,
                "application/octet-stream",
                fileName,
            )
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE, cause = t)
        } ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)

        try {
            copyFileToUri(source = sourceFile, destinationUri = createdUri)
        } catch (t: Throwable) {
            runCatching { DocumentsContract.deleteDocument(resolver, createdUri) }
            throw t
        }
    }

    fun pruneAutoBackups() {
        val treeUri = authorizedTreeUri() ?: return
        val parentDocId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull() ?: return
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val entries = mutableListOf<Pair<Uri, String>>()

        runCatching {
            resolver.query(
                childrenUri,
                arrayOf(
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE,
                ),
                null,
                null,
                null,
            )?.use { cursor ->
                val idIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
                val nameIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
                val mimeIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_MIME_TYPE)
                while (cursor.moveToNext()) {
                    val mime = if (cursor.isNull(mimeIdx)) "" else cursor.getString(mimeIdx)
                    if (mime == DocumentsContract.Document.MIME_TYPE_DIR) continue
                    val docId = cursor.getString(idIdx)
                    val displayName = cursor.getString(nameIdx) ?: continue
                    val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
                    entries += docUri to displayName
                }
            }
        }

        val toDelete = BackupRetention.itemsToDelete(entries)
        for (uri in toDelete) {
            runCatching { DocumentsContract.deleteDocument(resolver, uri) }
        }
    }

    fun copyFileToUri(source: File, destinationUri: Uri) {
        try {
            resolver.openOutputStream(destinationUri, "wt")?.use { output ->
                FileInputStream(source).use { input ->
                    input.copyTo(output, bufferSize = 64 * 1024)
                }
                output.flush()
            } ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        } catch (e: SecurityServiceException) {
            throw e
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE, cause = t)
        }
    }

    fun copyBytesToUri(bytes: ByteArray, destinationUri: Uri) {
        try {
            resolver.openOutputStream(destinationUri, "wt")?.use { output ->
                output.write(bytes)
                output.flush()
            } ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        } catch (e: SecurityServiceException) {
            throw e
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE, cause = t)
        }
    }

    fun copyUriToTempFile(sourceUri: Uri, destinationFile: File) {
        destinationFile.parentFile?.mkdirs()
        try {
            resolver.openInputStream(sourceUri)?.use { input ->
                FileOutputStream(destinationFile).use { output ->
                    input.copyTo(output, bufferSize = 64 * 1024)
                    output.fd.sync()
                }
            } ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
        } catch (e: SecurityServiceException) {
            throw e
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP, cause = t)
        }
    }

    companion object {
        private const val PREFS_NAME = "abacus_saf_prefs"
        private const val KEY_TREE_URI = "backup_tree_uri"
    }
}
