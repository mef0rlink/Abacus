package com.abacus.data.crypto

import android.app.Activity
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import com.abacus.core.application.SecurityServiceException
import java.io.File
import java.nio.ByteBuffer
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.util.UUID
import java.util.concurrent.Executor
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Android KeyStore + native platform `android.hardware.biometrics.BiometricPrompt`
 * implementation (zero external biometric libraries).
 *
 * Biometric keys are hardware-bound with `setUserAuthenticationRequired(true)` and
 * `setInvalidatedByBiometricEnrollment(true)`, so adding/removing system biometrics
 * permanently invalidates the biometric unwrap path without affecting password or recovery key paths.
 */
class AndroidBiometricKeyStore(
    private val context: Context,
    private val activityProvider: () -> Activity?,
    private val namespace: String = "default",
) : LocalCredentialStore {

    @Serializable
    private data class SealedBlob(
        val ivHex: String,
        val ciphertextHex: String,
    )

    private val lock = Any()
    private var epoch: Int = 0
    private var activeCancellation: CancellationSignal? = null

    private val credentialDir: File
        get() = File(File(context.noBackupFilesDir, "abacus_creds"), sanitizeNamespace(namespace))

    override val biometricAvailable: Boolean
        get() = checkBiometricAvailable()

    override fun isBiometricEnrolled(generationId: String): Boolean =
        enrollmentMarkerFile(generationId).exists()

    override suspend fun bindBiometric(dek: ByteArray, generationId: String) {
        if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
        }
        val activity = activityProvider()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        if (!biometricAvailable) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }
        val alias = biometricAlias(generationId)
        val cipher = try {
            deleteKeyStoreAlias(alias)
            val key = generateBiometricKey(alias)
            Cipher.getInstance(AES_GCM_TRANSFORMATION).apply {
                init(Cipher.ENCRYPT_MODE, key)
            }
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.KEYSTORE_ERROR, cause = e)
        }

        val authenticatedCipher = authenticateWithCryptoObject(
            activity = activity,
            title = "启用生物识别解锁",
            subtitle = "验证指纹或面容以绑定本机加密账本",
            negativeButtonText = "取消",
            cipher = cipher,
        )

        val encrypted = try {
            authenticatedCipher.doFinal(dek)
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.KEYSTORE_ERROR, cause = e)
        }
        val iv = authenticatedCipher.iv
            ?: throw SecurityServiceException(SecurityServiceException.Reason.KEYSTORE_ERROR)
        writeSealedBlob(
            file = biometricBlobFile(generationId),
            blob = SealedBlob(ivHex = iv.toHex(), ciphertextHex = encrypted.toHex()),
        )
        writeBytesAtomic(enrollmentMarkerFile(generationId), byteArrayOf(1))
    }

    override suspend fun unlockBiometric(generationId: String): ByteArray {
        val blobFile = biometricBlobFile(generationId)
        if (!blobFile.exists()) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }
        val blob = readSealedBlob(blobFile)
        val iv = blob.ivHex.hexToBytesOrNull()
        val ciphertext = blob.ciphertextHex.hexToBytesOrNull()
        if (iv == null || ciphertext == null || iv.size != KeyEnvelope.NONCE_BYTE_COUNT) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }

        val activity = activityProvider()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        if (!biometricAvailable) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }

        val alias = biometricAlias(generationId)
        val cipher = try {
            val key = loadKeyStoreKey(alias)
                ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
            Cipher.getInstance(AES_GCM_TRANSFORMATION).apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, iv))
            }
        } catch (e: KeyPermanentlyInvalidatedException) {
            deleteKeyStoreAlias(alias)
            blobFile.delete()
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE, cause = e)
        } catch (e: SecurityServiceException) {
            throw e
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE, cause = e)
        }

        val authenticatedCipher = authenticateWithCryptoObject(
            activity = activity,
            title = "解锁 Abacus 账本",
            subtitle = "请使用指纹或面容解锁",
            negativeButtonText = "使用密码",
            cipher = cipher,
        )

        val dek = try {
            authenticatedCipher.doFinal(ciphertext)
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE, cause = e)
        }
        if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
            dek.wipe()
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }
        return dek
    }

    override fun removeBiometricKey(generationId: String) {
        deleteKeyStoreAlias(biometricAlias(generationId))
        biometricBlobFile(generationId).delete()
    }

    override fun removeGeneration(generationId: String) {
        removeBiometricKey(generationId)
        enrollmentMarkerFile(generationId).delete()
        storeProtectedSecret("automatic-$generationId", null)
    }

    override fun invalidate() {
        val signal: CancellationSignal?
        synchronized(lock) {
            epoch += 1
            signal = activeCancellation
            activeCancellation = null
        }
        signal?.cancel()
    }

    override fun storeProtectedSecret(account: String, secret: ByteArray?) {
        val file = secretBlobFile(account)
        if (secret == null) {
            file.delete()
            return
        }
        val key = getOrCreateLocalSecretKey()
        val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val encrypted = cipher.doFinal(secret)
        val iv = cipher.iv
        writeSealedBlob(file, SealedBlob(ivHex = iv.toHex(), ciphertextHex = encrypted.toHex()))
    }

    override fun loadProtectedSecret(account: String): ByteArray? {
        val file = secretBlobFile(account)
        if (!file.exists()) return null
        return try {
            val blob = readSealedBlob(file)
            val iv = blob.ivHex.hexToBytesOrNull() ?: return null
            val ciphertext = blob.ciphertextHex.hexToBytesOrNull() ?: return null
            val key = loadKeyStoreKey(localSecretAlias()) ?: return null
            val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, iv))
            cipher.doFinal(ciphertext)
        } catch (_: Throwable) {
            null
        }
    }

    private fun checkBiometricAvailable(): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val manager = context.getSystemService(BiometricManager::class.java) ?: return false
            return manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
                BiometricManager.BIOMETRIC_SUCCESS
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val manager = context.getSystemService(BiometricManager::class.java) ?: return false
            @Suppress("DEPRECATION")
            return manager.canAuthenticate() == BiometricManager.BIOMETRIC_SUCCESS
        }
        return false
    }

    private suspend fun authenticateWithCryptoObject(
        activity: Activity,
        title: String,
        subtitle: String,
        negativeButtonText: String,
        cipher: Cipher,
    ): Cipher {
        val token: Int
        val signal = CancellationSignal()
        synchronized(lock) {
            token = epoch
            activeCancellation?.cancel()
            activeCancellation = signal
        }

        return suspendCancellableCoroutine { continuation ->
            val executor: Executor = activity.mainExecutor
            val builder = BiometricPrompt.Builder(activity)
                .setTitle(title)
                .setSubtitle(subtitle)
                .setNegativeButton(negativeButtonText, executor) { _, _ ->
                    finishPromptError(
                        token = token,
                        continuation = continuation,
                        exception = SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED),
                    )
                }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                builder.setConfirmationRequired(false)
            }

            continuation.invokeOnCancellation {
                signal.cancel()
            }

            val callback = object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    val resultCipher = result.cryptoObject?.cipher
                    val validEpoch = synchronized(lock) {
                        if (activeCancellation === signal) activeCancellation = null
                        token == epoch
                    }
                    if (!validEpoch || resultCipher == null) {
                        if (continuation.isActive) {
                            continuation.resumeWith(
                                Result.failure(
                                    SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED),
                                ),
                            )
                        }
                        return
                    }
                    if (continuation.isActive) {
                        continuation.resumeWith(Result.success(resultCipher))
                    }
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    val reason = when (errorCode) {
                        BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
                        BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED ->
                            SecurityServiceException.Reason.OPERATION_CANCELLED

                        BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT,
                        BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT,
                        BiometricPrompt.BIOMETRIC_ERROR_HW_UNAVAILABLE,
                        BiometricPrompt.BIOMETRIC_ERROR_NO_BIOMETRICS,
                        BiometricPrompt.BIOMETRIC_ERROR_HW_NOT_PRESENT,
                        BiometricPrompt.BIOMETRIC_ERROR_SECURITY_UPDATE_REQUIRED ->
                            SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE

                        else -> SecurityServiceException.Reason.BIOMETRIC_AUTHENTICATION_FAILED
                    }
                    finishPromptError(
                        token = token,
                        continuation = continuation,
                        exception = SecurityServiceException(reason),
                    )
                }

                override fun onAuthenticationFailed() {
                    // System BiometricPrompt keeps the sheet open for retries inside the platform prompt
                    // until succeeded, locked out, or cancelled by the user.
                }
            }

            try {
                builder.build().authenticate(
                    BiometricPrompt.CryptoObject(cipher),
                    signal,
                    executor,
                    callback,
                )
            } catch (t: Throwable) {
                finishPromptError(
                    token = token,
                    continuation = continuation,
                    exception = SecurityServiceException(
                        SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE,
                        cause = t,
                    ),
                )
            }
        }
    }

    private fun finishPromptError(
        token: Int,
        continuation: CancellableContinuation<Cipher>,
        exception: SecurityServiceException,
    ) {
        synchronized(lock) {
            if (token == epoch) {
                activeCancellation = null
            }
        }
        if (continuation.isActive) {
            continuation.resumeWith(Result.failure(exception))
        }
    }

    private fun generateBiometricKey(alias: String): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            @Suppress("DEPRECATION")
            builder.setUserAuthenticationValidityDurationSeconds(-1)
        }

        generator.init(builder.build())
        return generator.generateKey()
    }

    private fun getOrCreateLocalSecretKey(): SecretKey {
        loadKeyStoreKey(localSecretAlias())?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            localSecretAlias(),
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun loadKeyStoreKey(alias: String): SecretKey? {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        return ks.getKey(alias, null) as? SecretKey
    }

    private fun deleteKeyStoreAlias(alias: String) {
        runCatching {
            val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            if (ks.containsAlias(alias)) {
                ks.deleteEntry(alias)
            }
        }
    }

    private fun biometricAlias(generationId: String): String =
        "abacus_bio_kek_${sanitizeNamespace(namespace)}_$generationId"

    private fun localSecretAlias(): String =
        "abacus_local_secret_kek_${sanitizeNamespace(namespace)}"

    private fun biometricBlobFile(generationId: String): File =
        File(credentialDir, "bio-$generationId.json")

    private fun enrollmentMarkerFile(generationId: String): File =
        File(credentialDir, "bio-enrolled-$generationId.flag")

    private fun secretBlobFile(account: String): File =
        File(credentialDir, "sec-${sanitizeNamespace(account)}.json")

    private fun writeSealedBlob(file: File, blob: SealedBlob) {
        val json = Json.encodeToString(blob).toByteArray(Charsets.UTF_8)
        writeBytesAtomic(file, json)
    }

    private fun readSealedBlob(file: File): SealedBlob {
        val text = file.readText(Charsets.UTF_8)
        return Json.decodeFromString(text)
    }

    private fun writeBytesAtomic(target: File, bytes: ByteArray) {
        val parent = target.parentFile ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        parent.mkdirs()
        val temp = File(parent, ".pending-${UUID.randomUUID()}")
        try {
            temp.outputStream().use { out ->
                out.write(bytes)
                out.fd.sync()
            }
            if (!temp.renameTo(target)) {
                target.delete()
                if (!temp.renameTo(target)) {
                    throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
                }
            }
        } finally {
            if (temp.exists()) temp.delete()
        }
    }

    private fun sanitizeNamespace(raw: String): String =
        raw.replace(Regex("[^A-Za-z0-9._-]"), "_")

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val AES_GCM_TRANSFORMATION = "AES/GCM/NoPadding"

        private fun ByteArray.toHex(): String =
            joinToString(separator = "") { "%02x".format(it.toInt() and 0xFF) }

        private fun String.hexToBytesOrNull(): ByteArray? {
            if (length % 2 != 0) return null
            val out = ByteArray(length / 2)
            for (i in out.indices) {
                val hi = Character.digit(this[i * 2], 16)
                val lo = Character.digit(this[i * 2 + 1], 16)
                if (hi < 0 || lo < 0) return null
                out[i] = ((hi shl 4) or lo).toByte()
            }
            return out
        }
    }
}
