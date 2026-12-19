package com.abacus.data.crypto

import java.util.Base64
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Exception raised while constructing, decoding, validating, or unwrapping a [KeyEnvelope].
 */
class KeyEnvelopeException(
    val reason: Reason,
    message: String,
    cause: Throwable? = null,
) : RuntimeException(message, cause) {
    enum class Reason {
        MALFORMED,
        UNSUPPORTED_FORMAT_VERSION,
        INVALID_KDF_PARAMETERS,
        INSUFFICIENT_ITERATIONS,
        EXCESSIVE_ITERATIONS,
        INVALID_SALT_LENGTH,
        INVALID_KEY_LENGTH,
        EMPTY_PASSPHRASE,
        AUTHENTICATION_FAILED,
    }
}

@Serializable
data class Pbkdf2Parameters(
    val algorithm: String = ALGORITHM_IDENTIFIER,
    val iterations: Int = DEFAULT_ITERATIONS,
    val salt: String,
    val keyLength: Int = DERIVED_KEY_LENGTH,
) {
    fun saltBytes(): ByteArray = decodeBase64(salt, "salt")

    fun validate() {
        if (algorithm != ALGORITHM_IDENTIFIER) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.INVALID_KDF_PARAMETERS,
                "Unsupported KDF algorithm '$algorithm'",
            )
        }
        if (iterations < MINIMUM_ITERATIONS) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.INSUFFICIENT_ITERATIONS,
                "Iterations $iterations below minimum $MINIMUM_ITERATIONS",
            )
        }
        if (iterations > MAXIMUM_ITERATIONS) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.EXCESSIVE_ITERATIONS,
                "Iterations $iterations exceeds maximum $MAXIMUM_ITERATIONS",
            )
        }
        val decodedSalt = saltBytes()
        if (decodedSalt.size < SALT_LENGTH) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.INVALID_SALT_LENGTH,
                "Salt length ${decodedSalt.size} below minimum $SALT_LENGTH",
            )
        }
        if (keyLength != DERIVED_KEY_LENGTH) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.INVALID_KEY_LENGTH,
                "Derived key length $keyLength != expected $DERIVED_KEY_LENGTH",
            )
        }
    }

    companion object {
        const val ALGORITHM_IDENTIFIER: String = "PBKDF2-HMAC-SHA256"
        const val MINIMUM_ITERATIONS: Int = 100_000
        const val MAXIMUM_ITERATIONS: Int = 2_000_000
        const val DEFAULT_ITERATIONS: Int = 210_000
        const val SALT_LENGTH: Int = 16
        const val DERIVED_KEY_LENGTH: Int = 32

        fun create(
            saltBytes: ByteArray,
            iterations: Int = DEFAULT_ITERATIONS,
        ): Pbkdf2Parameters {
            val params = Pbkdf2Parameters(
                algorithm = ALGORITHM_IDENTIFIER,
                iterations = iterations,
                salt = Base64.getEncoder().encodeToString(saltBytes),
                keyLength = DERIVED_KEY_LENGTH,
            )
            params.validate()
            return params
        }
    }
}

@Serializable
data class AesGcmWrappedKey(
    val nonce: String,
    val ciphertext: String,
    val tag: String,
) {
    fun nonceBytes(): ByteArray = decodeBase64(nonce, "nonce")

    fun ciphertextBytes(): ByteArray = decodeBase64(ciphertext, "ciphertext")

    fun tagBytes(): ByteArray = decodeBase64(tag, "tag")

    fun validate() {
        val nonceSize = nonceBytes().size
        if (nonceSize != KeyEnvelope.NONCE_BYTE_COUNT) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.MALFORMED,
                "Nonce must be ${KeyEnvelope.NONCE_BYTE_COUNT} bytes, got $nonceSize",
            )
        }
        val cipherSize = ciphertextBytes().size
        if (cipherSize != KeyEnvelope.DEK_BYTE_COUNT) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.MALFORMED,
                "Ciphertext must be ${KeyEnvelope.DEK_BYTE_COUNT} bytes, got $cipherSize",
            )
        }
        val tagSize = tagBytes().size
        if (tagSize != KeyEnvelope.TAG_BYTE_COUNT) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.MALFORMED,
                "Tag must be ${KeyEnvelope.TAG_BYTE_COUNT} bytes, got $tagSize",
            )
        }
    }

    companion object {
        fun create(
            nonceBytes: ByteArray,
            ciphertextBytes: ByteArray,
            tagBytes: ByteArray,
        ): AesGcmWrappedKey {
            val encoder = Base64.getEncoder()
            val wrapped = AesGcmWrappedKey(
                nonce = encoder.encodeToString(nonceBytes),
                ciphertext = encoder.encodeToString(ciphertextBytes),
                tag = encoder.encodeToString(tagBytes),
            )
            wrapped.validate()
            return wrapped
        }
    }
}

/**
 * Versioned, out-of-database key envelope matching the macOS JSON schema.
 */
@Serializable
data class KeyEnvelope(
    val formatVersion: Int = CURRENT_FORMAT_VERSION,
    val kdf: Pbkdf2Parameters,
    val wrappedDEK: AesGcmWrappedKey,
    val createdAtEpochSeconds: Long,
) {
    fun validate() {
        if (formatVersion != CURRENT_FORMAT_VERSION) {
            throw KeyEnvelopeException(
                KeyEnvelopeException.Reason.UNSUPPORTED_FORMAT_VERSION,
                "Unsupported envelope formatVersion $formatVersion",
            )
        }
        kdf.validate()
        wrappedDEK.validate()
    }

    fun encodeJson(): String {
        validate()
        return strictJson.encodeToString(this)
    }

    companion object {
        const val CURRENT_FORMAT_VERSION: Int = 1
        const val DEK_BYTE_COUNT: Int = 32
        const val NONCE_BYTE_COUNT: Int = 12
        const val TAG_BYTE_COUNT: Int = 16

        private val strictJson = Json {
            ignoreUnknownKeys = false
            prettyPrint = true
            encodeDefaults = true
        }

        fun decodeJson(jsonText: String): KeyEnvelope {
            val envelope = try {
                strictJson.decodeFromString<KeyEnvelope>(jsonText)
            } catch (e: SerializationException) {
                throw KeyEnvelopeException(
                    KeyEnvelopeException.Reason.MALFORMED,
                    "Malformed key envelope JSON",
                    e,
                )
            } catch (e: IllegalArgumentException) {
                throw KeyEnvelopeException(
                    KeyEnvelopeException.Reason.MALFORMED,
                    "Invalid key envelope JSON",
                    e,
                )
            }
            envelope.validate()
            return envelope
        }
    }
}

private fun decodeBase64(encoded: String, fieldName: String): ByteArray {
    return try {
        Base64.getDecoder().decode(encoded)
    } catch (e: IllegalArgumentException) {
        throw KeyEnvelopeException(
            KeyEnvelopeException.Reason.MALFORMED,
            "Invalid base64 for field '$fieldName'",
            e,
        )
    }
}
