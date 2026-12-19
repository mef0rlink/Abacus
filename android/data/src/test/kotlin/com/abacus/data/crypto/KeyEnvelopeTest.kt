package com.abacus.data.crypto

import java.io.File
import java.nio.file.Files
import java.util.Base64
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class KeyEnvelopeTest {
    private val service = KeyEnvelopeService()

    @Test
    fun roundTripAndTamperRejection() {
        val created = service.createEnvelope(
            passphrase = "correct horse battery staple",
            iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS,
            nowEpochSeconds = 1_790_000_000L,
        )
        try {
            val unwrapped = service.unwrapDek("correct horse battery staple", created.envelope)
            try {
                assertArrayEquals(created.dek, unwrapped)
            } finally {
                unwrapped.wipe()
            }

            assertThrowsReason(KeyEnvelopeException.Reason.AUTHENTICATION_FAILED) {
                service.unwrapDek("wrong passphrase", created.envelope)
            }

            // Tamper ciphertext
            val badCipher = created.envelope.wrappedDEK.ciphertextBytes().also { it[0] = (it[0].toInt() xor 0x01).toByte() }
            val tamperedCipherEnvelope = created.envelope.copy(
                wrappedDEK = created.envelope.wrappedDEK.copy(
                    ciphertext = Base64.getEncoder().encodeToString(badCipher),
                ),
            )
            assertThrowsReason(KeyEnvelopeException.Reason.AUTHENTICATION_FAILED) {
                service.unwrapDek("correct horse battery staple", tamperedCipherEnvelope)
            }

            // Tamper tag
            val badTag = created.envelope.wrappedDEK.tagBytes().also { it[0] = (it[0].toInt() xor 0x01).toByte() }
            val tamperedTagEnvelope = created.envelope.copy(
                wrappedDEK = created.envelope.wrappedDEK.copy(
                    tag = Base64.getEncoder().encodeToString(badTag),
                ),
            )
            assertThrowsReason(KeyEnvelopeException.Reason.AUTHENTICATION_FAILED) {
                service.unwrapDek("correct horse battery staple", tamperedTagEnvelope)
            }

            // Tamper nonce
            val badNonce = created.envelope.wrappedDEK.nonceBytes().also { it[0] = (it[0].toInt() xor 0x01).toByte() }
            val tamperedNonceEnvelope = created.envelope.copy(
                wrappedDEK = created.envelope.wrappedDEK.copy(
                    nonce = Base64.getEncoder().encodeToString(badNonce),
                ),
            )
            assertThrowsReason(KeyEnvelopeException.Reason.AUTHENTICATION_FAILED) {
                service.unwrapDek("correct horse battery staple", tamperedNonceEnvelope)
            }
        } finally {
            created.dek.wipe()
        }
    }

    @Test
    fun boundsEnforcedOnCreateAndDecode() {
        assertThrowsReason(KeyEnvelopeException.Reason.EMPTY_PASSPHRASE) {
            service.createEnvelope(passphrase = "", iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS)
        }
        assertThrowsReason(KeyEnvelopeException.Reason.INSUFFICIENT_ITERATIONS) {
            service.createEnvelope(passphrase = "secret", iterations = 99_999)
        }
        assertThrowsReason(KeyEnvelopeException.Reason.EXCESSIVE_ITERATIONS) {
            service.createEnvelope(passphrase = "secret", iterations = 2_000_001)
        }
        assertThrowsReason(KeyEnvelopeException.Reason.INVALID_SALT_LENGTH) {
            Pbkdf2Parameters.create(saltBytes = ByteArray(15), iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS)
        }

        val created = service.createEnvelope("secret", iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS)
        try {
            val base = created.envelope

            // Decode checks: insufficient iterations
            val lowIterJson = base.copy(kdf = base.kdf.copy(iterations = 99_999))
            assertThrowsReason(KeyEnvelopeException.Reason.INSUFFICIENT_ITERATIONS) {
                KeyEnvelope.decodeJson(Json.encodeToString(KeyEnvelope.serializer(), lowIterJson))
            }

            // Decode checks: excessive iterations
            val highIterJson = base.copy(kdf = base.kdf.copy(iterations = 2_000_001))
            assertThrowsReason(KeyEnvelopeException.Reason.EXCESSIVE_ITERATIONS) {
                KeyEnvelope.decodeJson(Json.encodeToString(KeyEnvelope.serializer(), highIterJson))
            }

            // Decode checks: short salt
            val shortSaltJson = base.copy(
                kdf = base.kdf.copy(salt = Base64.getEncoder().encodeToString(ByteArray(15))),
            )
            assertThrowsReason(KeyEnvelopeException.Reason.INVALID_SALT_LENGTH) {
                KeyEnvelope.decodeJson(Json.encodeToString(KeyEnvelope.serializer(), shortSaltJson))
            }

            // Decode checks: unsupported formatVersion
            val badVersion = base.copy(formatVersion = 2)
            assertThrowsReason(KeyEnvelopeException.Reason.UNSUPPORTED_FORMAT_VERSION) {
                KeyEnvelope.decodeJson(Json.encodeToString(KeyEnvelope.serializer(), badVersion))
            }

            // Decode checks: invalid nonce length
            val badNonceLen = base.copy(
                wrappedDEK = base.wrappedDEK.copy(nonce = Base64.getEncoder().encodeToString(ByteArray(11))),
            )
            assertThrowsReason(KeyEnvelopeException.Reason.MALFORMED) {
                KeyEnvelope.decodeJson(Json.encodeToString(KeyEnvelope.serializer(), badNonceLen))
            }
        } finally {
            created.dek.wipe()
        }
    }

    @Test
    fun jsonKeysMatchMacOsContract() {
        val created = service.createEnvelope("secret", iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS)
        try {
            val jsonText = created.envelope.encodeJson()
            val root = Json.parseToJsonElement(jsonText).jsonObject
            assertEquals(
                setOf("formatVersion", "kdf", "wrappedDEK", "createdAtEpochSeconds"),
                root.keys,
            )
            assertEquals(
                setOf("algorithm", "iterations", "salt", "keyLength"),
                root.getValue("kdf").jsonObject.keys,
            )
            assertEquals(
                setOf("nonce", "ciphertext", "tag"),
                root.getValue("wrappedDEK").jsonObject.keys,
            )

            val decoded = KeyEnvelope.decodeJson(jsonText)
            assertEquals(created.envelope, decoded)
            assertTrue(created.envelope.kdf.saltBytes().size == 16)
        } finally {
            created.dek.wipe()
        }
    }

    @Test
    fun calibratedIterationsClampsBounds() {
        val fast = service.calibratedIterations(targetMillis = 300) { 1_000_000L } // 1ms
        assertEquals(Pbkdf2Parameters.MAXIMUM_ITERATIONS, fast)

        val slow = service.calibratedIterations(targetMillis = 300) { 10_000_000_000L } // 10s
        assertEquals(Pbkdf2Parameters.MINIMUM_ITERATIONS, slow)

        val medium = service.calibratedIterations(targetMillis = 300) { 100_000_000L } // 100ms
        assertEquals(300_000, medium)
    }

    @Test
    fun fileStoreSaveLoadAndAtomicOverwrite() {
        val tempDir = Files.createTempDirectory("abacus-p0-envelope").toFile()
        val store = KeyEnvelopeFileStore()
        val created1 = service.createEnvelope(
            passphrase = "first passphrase",
            iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS,
            nowEpochSeconds = 1_790_000_001L,
        )
        val created2 = service.createEnvelope(
            passphrase = "second passphrase",
            iterations = Pbkdf2Parameters.MINIMUM_ITERATIONS,
            nowEpochSeconds = 1_790_000_002L,
        )
        try {
            val file = File(tempDir, "envelope.json")
            val tmpFile = File(tempDir, "envelope.json.tmp")

            store.save(created1.envelope, file)
            assertEquals(created1.envelope, store.load(file))
            assertFalse("Temporary file must not remain after save", tmpFile.exists())

            store.save(created2.envelope, file)
            assertEquals(created2.envelope, store.load(file))
            assertFalse("Temporary file must not remain after overwrite", tmpFile.exists())
        } finally {
            created1.dek.wipe()
            created2.dek.wipe()
            tempDir.deleteRecursively()
        }
    }

    private fun assertThrowsReason(expected: KeyEnvelopeException.Reason, block: () -> Unit) {
        try {
            block()
            fail("Expected KeyEnvelopeException($expected) but no exception was thrown")
        } catch (e: KeyEnvelopeException) {
            assertEquals(expected, e.reason)
        }
    }
}
