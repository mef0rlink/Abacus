package com.abacus.data.crypto

import com.abacus.core.application.SecurityServiceException
import java.security.GeneralSecurityException
import java.security.SecureRandom
import java.time.Instant
import java.util.Base64
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Multi-path security envelope (format v2) protecting one generation's DEK via:
 * 1. Application password (`KeyEnvelope` PBKDF2 + AES-256-GCM)
 * 2. 256-bit Base32 recovery key (`HKDF-SHA256` + AES-256-GCM with AAD)
 */
@Serializable
data class SecurityEnvelope(
    val formatVersion: Int = CURRENT_FORMAT_VERSION,
    val generationID: String,
    val password: KeyEnvelope,
    val recoverySalt: String,
    val recoveryWrappedDEK: String,
) {
    fun validate() {
        if (formatVersion != CURRENT_FORMAT_VERSION) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE)
        }
        val validUuid = runCatching { UUID.fromString(generationID) }.isSuccess
        if (!validUuid) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE)
        }
        try {
            password.validate()
        } catch (e: KeyEnvelopeException) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE, cause = e)
        }
        val salt = decodeBase64(recoverySalt)
        val wrapped = decodeBase64(recoveryWrappedDEK)
        if (salt.size != RECOVERY_SALT_BYTES || wrapped.size != RECOVERY_WRAPPED_BYTES) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE)
        }
    }

    fun unwrapWithPassword(passphrase: String): ByteArray {
        validate()
        return try {
            KeyEnvelopeService().unwrapDek(passphrase = passphrase, envelope = password)
        } catch (e: KeyEnvelopeException) {
            throw SecurityServiceException(
                SecurityServiceException.Reason.INVALID_BACKUP,
                "应用密码不正确",
                e,
            )
        }
    }

    fun unwrapWithRecovery(recovery: RecoveryKey): ByteArray {
        validate()
        val salt = decodeBase64(recoverySalt)
        val combined = decodeBase64(recoveryWrappedDEK)
        val nonce = combined.copyOfRange(0, KeyEnvelope.NONCE_BYTE_COUNT)
        val ciphertextAndTag = combined.copyOfRange(KeyEnvelope.NONCE_BYTE_COUNT, combined.size)
        val kek = recovery.wrappingKey(salt)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(
                Cipher.DECRYPT_MODE,
                SecretKeySpec(kek, "AES"),
                GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce),
            )
            cipher.updateAAD(RECOVERY_ENVELOPE_AAD)
            val dek = cipher.doFinal(ciphertextAndTag)
            if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
                dek.wipe()
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
            }
            dek
        } catch (e: SecurityServiceException) {
            throw e
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY, cause = e)
        } finally {
            kek.wipe()
        }
    }

    fun reassigned(toGenerationId: String): SecurityEnvelope {
        validate()
        return copy(generationID = toGenerationId).also { it.validate() }
    }

    fun encodeJson(): String {
        validate()
        return strictJson.encodeToString(this)
    }

    private fun decodeBase64(value: String): ByteArray =
        try {
            Base64.getDecoder().decode(value)
        } catch (e: IllegalArgumentException) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE, cause = e)
        }

    companion object {
        const val CURRENT_FORMAT_VERSION: Int = 2
        const val MINIMUM_PASSWORD_LENGTH: Int = 8
        private const val RECOVERY_SALT_BYTES: Int = 32
        private const val RECOVERY_WRAPPED_BYTES: Int =
            KeyEnvelope.NONCE_BYTE_COUNT + KeyEnvelope.DEK_BYTE_COUNT + KeyEnvelope.TAG_BYTE_COUNT
        private val RECOVERY_ENVELOPE_AAD = "Abacus recovery envelope v1".toByteArray(Charsets.UTF_8)

        private val strictJson = Json {
            ignoreUnknownKeys = false
            prettyPrint = true
            encodeDefaults = true
        }

        fun create(
            dek: ByteArray,
            password: String,
            recovery: RecoveryKey,
            generationId: String,
            iterations: Int? = null,
            nowEpochSeconds: Long = Instant.now().epochSecond,
            random: SecureRandom = SecureRandom(),
        ): SecurityEnvelope {
            if (password.length < MINIMUM_PASSWORD_LENGTH) {
                throw SecurityServiceException(SecurityServiceException.Reason.PASSWORD_TOO_SHORT)
            }
            if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
            val service = KeyEnvelopeService(random)
            val resolvedIterations = iterations ?: service.calibratedIterations()
            val passwordEnvelope = service.wrapDek(
                dek = dek,
                passphrase = password,
                iterations = resolvedIterations,
                nowEpochSeconds = nowEpochSeconds,
            )

            val salt = ByteArray(RECOVERY_SALT_BYTES).also(random::nextBytes)
            val nonce = ByteArray(KeyEnvelope.NONCE_BYTE_COUNT).also(random::nextBytes)
            val recoveryKek = recovery.wrappingKey(salt)
            val combined = try {
                val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                cipher.init(
                    Cipher.ENCRYPT_MODE,
                    SecretKeySpec(recoveryKek, "AES"),
                    GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce),
                )
                cipher.updateAAD(RECOVERY_ENVELOPE_AAD)
                val sealed = cipher.doFinal(dek)
                ByteArray(nonce.size + sealed.size).also { out ->
                    System.arraycopy(nonce, 0, out, 0, nonce.size)
                    System.arraycopy(sealed, 0, out, nonce.size, sealed.size)
                }
            } finally {
                recoveryKek.wipe()
            }

            val encoder = Base64.getEncoder()
            return SecurityEnvelope(
                formatVersion = CURRENT_FORMAT_VERSION,
                generationID = generationId,
                password = passwordEnvelope,
                recoverySalt = encoder.encodeToString(salt),
                recoveryWrappedDEK = encoder.encodeToString(combined),
            ).also { it.validate() }
        }

        fun decodeJson(jsonText: String): SecurityEnvelope {
            val envelope = try {
                strictJson.decodeFromString<SecurityEnvelope>(jsonText)
            } catch (e: SerializationException) {
                throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE, cause = e)
            } catch (e: IllegalArgumentException) {
                throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE, cause = e)
            }
            envelope.validate()
            return envelope
        }
    }
}
