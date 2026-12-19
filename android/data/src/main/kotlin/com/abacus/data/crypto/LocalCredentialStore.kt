package com.abacus.data.crypto

/**
 * Platform-independent local credential store contract for biometric DEK binding
 * and keystore-protected local secrets (launch-authorization token and remembered backup password).
 */
interface LocalCredentialStore {
    val biometricAvailable: Boolean

    fun isBiometricEnrolled(generationId: String): Boolean

    suspend fun bindBiometric(dek: ByteArray, generationId: String)

    suspend fun unlockBiometric(generationId: String): ByteArray

    fun removeBiometricKey(generationId: String)

    fun removeGeneration(generationId: String)

    fun invalidate()

    fun storeProtectedSecret(account: String, secret: ByteArray?)

    fun loadProtectedSecret(account: String): ByteArray?
}
