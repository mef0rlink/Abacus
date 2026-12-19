package com.abacus.data.crypto

import java.security.GeneralSecurityException
import java.security.SecureRandom
import java.time.Instant
import javax.crypto.Cipher
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.PBEKeySpec
import javax.crypto.spec.SecretKeySpec
import kotlin.math.max

/**
 * Result of creating a new [KeyEnvelope] along with the freshly generated plaintext 256-bit DEK.
 * Callers must wipe [dek] when done.
 */
class CreatedEnvelope(
    val envelope: KeyEnvelope,
    val dek: ByteArray,
)

/**
 * Creates, unwraps, and calibrates out-of-database [KeyEnvelope] instances.
 */
class KeyEnvelopeService(
    private val random: SecureRandom = SecureRandom(),
) {
    fun createEnvelope(
        passphrase: String,
        iterations: Int = Pbkdf2Parameters.DEFAULT_ITERATIONS,
        nowEpochSeconds: Long = Instant.now().epochSecond,
    ): CreatedEnvelope {
        val dek = ByteArray(KeyEnvelope.DEK_BYTE_COUNT).also(random::nextBytes)
        return try {
            val envelope = wrapDek(
                dek = dek,
                passphrase = passphrase,
                iterations = iterations,
                nowEpochSeconds = nowEpochSeconds,
            )
            CreatedEnvelope(envelope = envelope, dek = dek)
        } catch (t: Throwable) {
            dek.wipe()
            throw t
        }
    }

    fun wrapDek(
        dek: ByteArray,
        passphrase: String,
        iterations: Int = Pbkdf2Parameters.DEFAULT_ITERATIONS,
        nowEpochSeconds: Long = Instant.now().epochSecond,
    ): KeyEnvelope {
        if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.INVALID_KEY_LENGTH,
                "DEK must be ${KeyEnvelope.DEK_BYTE_COUNT} bytes, got ${dek.size}",
            )
        }
        if (passphrase.isEmpty()) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.EMPTY_PASSPHRASE,
                "Passphrase must not be empty",
            )
        }
        val salt = ByteArray(Pbkdf2Parameters.SALT_LENGTH).also(random::nextBytes)
        val params = Pbkdf2Parameters.create(saltBytes = salt, iterations = iterations)
        val nonce = ByteArray(KeyEnvelope.NONCE_BYTE_COUNT).also(random::nextBytes)
        val kek = pbkdf2Sha256(passphrase, salt, params.iterations, params.keyLength)

        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            val keySpec = SecretKeySpec(kek, "AES")
            cipher.init(Cipher.ENCRYPT_MODE, keySpec, GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce))
            val sealed = cipher.doFinal(dek)
            val ciphertext = sealed.copyOfRange(0, KeyEnvelope.DEK_BYTE_COUNT)
            val tag = sealed.copyOfRange(
                KeyEnvelope.DEK_BYTE_COUNT,
                KeyEnvelope.DEK_BYTE_COUNT + KeyEnvelope.TAG_BYTE_COUNT,
            )
            val wrapped = AesGcmWrappedKey.create(
                nonceBytes = nonce,
                ciphertextBytes = ciphertext,
                tagBytes = tag,
            )
            val envelope = KeyEnvelope(
                formatVersion = KeyEnvelope.CURRENT_FORMAT_VERSION,
                kdf = params,
                wrappedDEK = wrapped,
                createdAtEpochSeconds = nowEpochSeconds,
            )
            envelope.validate()
            envelope
        } finally {
            kek.wipe()
        }
    }

    fun unwrapDek(passphrase: String, envelope: KeyEnvelope): ByteArray {
        envelope.validate()
        if (passphrase.isEmpty()) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.EMPTY_PASSPHRASE,
                "Passphrase must not be empty",
            )
        }
        val salt = envelope.kdf.saltBytes()
        val nonce = envelope.wrappedDEK.nonceBytes()
        val ciphertext = envelope.wrappedDEK.ciphertextBytes()
        val tag = envelope.wrappedDEK.tagBytes()
        val combined = ByteArray(ciphertext.size + tag.size)
        System.arraycopy(ciphertext, 0, combined, 0, ciphertext.size)
        System.arraycopy(tag, 0, combined, ciphertext.size, tag.size)

        val kek = pbkdf2Sha256(passphrase, salt, envelope.kdf.iterations, envelope.kdf.keyLength)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            val keySpec = SecretKeySpec(kek, "AES")
            cipher.init(Cipher.DECRYPT_MODE, keySpec, GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce))
            val dek = cipher.doFinal(combined)
            if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
                dek.wipe()
                throw KeyEnvelopeException(
                    KeyEnvelopeException.Reason.AUTHENTICATION_FAILED,
                    "Unexpected DEK length after decryption",
                )
            }
            dek
        } catch (e: KeyEnvelopeException) {
            throw e
        } catch (e: GeneralSecurityException) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.AUTHENTICATION_FAILED,
                "Envelope authentication failed",
                e,
            )
        } finally {
            kek.wipe()
        }
    }

    internal fun pbkdf2Sha256(
        passphrase: String,
        salt: ByteArray,
        iterations: Int,
        keyLengthBytes: Int,
    ): ByteArray {
        val chars = passphrase.toCharArray()
        val spec = PBEKeySpec(chars, salt, iterations, keyLengthBytes * 8)
        return try {
            val factory = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256")
            factory.generateSecret(spec).encoded
        } finally {
            chars.fill('\u0000')
            spec.clearPassword()
        }
    }

    fun calibratedIterations(
        targetMillis: Long = 300L,
        measureNanos: (Int) -> Long = { sampleIterations ->
            val sampleSalt = ByteArray(Pbkdf2Parameters.SALT_LENGTH).also(random::nextBytes)
            val start = System.nanoTime()
            val derived = pbkdf2Sha256(
                passphrase = "Abacus local KDF calibration",
                salt = sampleSalt,
                iterations = sampleIterations,
                keyLengthBytes = Pbkdf2Parameters.DERIVED_KEY_LENGTH,
            )
            val elapsed = System.nanoTime() - start
            derived.wipe()
            elapsed
        },
    ): Int {
        val sampleIterations = Pbkdf2Parameters.MINIMUM_ITERATIONS
        val elapsedNanos = max(1L, measureNanos(sampleIterations))
        val clampedTargetMillis = targetMillis.coerceIn(1L, 1_000L)
        val targetNanos = clampedTargetMillis * 1_000_000L
        val estimated = (sampleIterations.toLong() * targetNanos) / elapsedNanos
        return estimated
            .coerceIn(
                Pbkdf2Parameters.MINIMUM_ITERATIONS.toLong(),
                Pbkdf2Parameters.MAXIMUM_ITERATIONS.toLong(),
            )
            .toInt()
    }
}
