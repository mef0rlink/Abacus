import CommonCrypto
import CryptoKit
import Foundation

/// Errors raised while building or opening the versioned key envelope.
public enum KeyEnvelopeError: Error, Equatable, Sendable {
    case malformedEnvelope(String)
    case unsupportedFormatVersion(Int)
    case invalidKDFParameters(String)
    case insufficientIterations(actual: Int, minimum: Int)
    case excessiveIterations(actual: Int, maximum: Int)
    case invalidSaltLength(actual: Int, minimum: Int)
    case invalidKeyLength(actual: Int, expected: Int)
    case emptyPassphrase
    case keyDerivationFailed(Int32)
    /// AES-GCM authentication failed: wrong passphrase or tampered envelope.
    case authenticationFailed
    case randomGenerationFailed
}

/// Versioned PBKDF2-HMAC-SHA256 parameters stored in the envelope.
///
/// Bounds are part of the contract: an envelope with too few iterations (weak)
/// or too many (DoS) is rejected, both when built and when decoded from disk.
public struct PBKDF2Parameters: Equatable, Sendable, Codable {
    public static let algorithmIdentifier = "PBKDF2-HMAC-SHA256"
    public static let minimumIterations = 100_000
    public static let maximumIterations = 2_000_000
    /// Default chosen to sit near the architecture's ~300 ms M1 target; the exact
    /// timing must be re-measured on the target device before P6.
    public static let defaultIterations = 210_000
    public static let saltLength = 16
    public static let derivedKeyLength = 32

    public let algorithm: String
    public let iterations: Int
    public let salt: Data
    public let keyLength: Int

    public init(
        algorithm: String = PBKDF2Parameters.algorithmIdentifier,
        iterations: Int = PBKDF2Parameters.defaultIterations,
        salt: Data,
        keyLength: Int = PBKDF2Parameters.derivedKeyLength
    ) throws {
        try Self.validate(algorithm: algorithm, iterations: iterations, salt: salt, keyLength: keyLength)
        self.algorithm = algorithm
        self.iterations = iterations
        self.salt = salt
        self.keyLength = keyLength
    }

    private enum CodingKeys: String, CodingKey {
        case algorithm
        case iterations
        case salt
        case keyLength
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let algorithm = try container.decode(String.self, forKey: .algorithm)
        let iterations = try container.decode(Int.self, forKey: .iterations)
        let salt = try container.decode(Data.self, forKey: .salt)
        let keyLength = try container.decode(Int.self, forKey: .keyLength)
        // Delegates to the validating initializer, so tampered JSON cannot weaken the KDF.
        try self.init(algorithm: algorithm, iterations: iterations, salt: salt, keyLength: keyLength)
    }

    private static func validate(algorithm: String, iterations: Int, salt: Data, keyLength: Int) throws {
        guard algorithm == algorithmIdentifier else {
            throw KeyEnvelopeError.invalidKDFParameters("unsupported algorithm '\(algorithm)'")
        }
        guard iterations >= minimumIterations else {
            throw KeyEnvelopeError.insufficientIterations(actual: iterations, minimum: minimumIterations)
        }
        guard iterations <= maximumIterations else {
            throw KeyEnvelopeError.excessiveIterations(actual: iterations, maximum: maximumIterations)
        }
        guard salt.count >= saltLength else {
            throw KeyEnvelopeError.invalidSaltLength(actual: salt.count, minimum: saltLength)
        }
        guard keyLength == derivedKeyLength else {
            throw KeyEnvelopeError.invalidKeyLength(actual: keyLength, expected: derivedKeyLength)
        }
    }
}

/// AES-GCM ciphertext wrapping the random 256-bit DEK.
public struct AESGCMWrappedKey: Equatable, Sendable, Codable {
    public let nonce: Data
    public let ciphertext: Data
    public let tag: Data

    public init(nonce: Data, ciphertext: Data, tag: Data) {
        self.nonce = nonce
        self.ciphertext = ciphertext
        self.tag = tag
    }
}

/// Versioned, out-of-database key envelope.
///
/// It stores only the format version, KDF parameters, the AES-GCM-wrapped DEK and
/// a creation timestamp. It never contains ledger plaintext, account names or the
/// passphrase itself. Decoding re-validates every bound so a tampered file cannot
/// silently weaken the KDF.
public struct KeyEnvelope: Equatable, Sendable, Codable {
    public static let currentFormatVersion = 1
    public static let dekByteCount = 32
    public static let nonceByteCount = 12
    public static let tagByteCount = 16

    public let formatVersion: Int
    public let kdf: PBKDF2Parameters
    public let wrappedDEK: AESGCMWrappedKey
    public let createdAtEpochSeconds: Int64

    public init(
        formatVersion: Int = KeyEnvelope.currentFormatVersion,
        kdf: PBKDF2Parameters,
        wrappedDEK: AESGCMWrappedKey,
        createdAtEpochSeconds: Int64
    ) throws {
        try Self.validate(formatVersion: formatVersion, wrappedDEK: wrappedDEK)
        self.formatVersion = formatVersion
        self.kdf = kdf
        self.wrappedDEK = wrappedDEK
        self.createdAtEpochSeconds = createdAtEpochSeconds
    }

    private enum CodingKeys: String, CodingKey {
        case formatVersion
        case kdf
        case wrappedDEK
        case createdAtEpochSeconds
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let formatVersion = try container.decode(Int.self, forKey: .formatVersion)
        let kdf = try container.decode(PBKDF2Parameters.self, forKey: .kdf)
        let wrappedDEK = try container.decode(AESGCMWrappedKey.self, forKey: .wrappedDEK)
        let createdAtEpochSeconds = try container.decode(Int64.self, forKey: .createdAtEpochSeconds)
        try Self.validate(formatVersion: formatVersion, wrappedDEK: wrappedDEK)
        self.formatVersion = formatVersion
        self.kdf = kdf
        self.wrappedDEK = wrappedDEK
        self.createdAtEpochSeconds = createdAtEpochSeconds
    }

    private static func validate(formatVersion: Int, wrappedDEK: AESGCMWrappedKey) throws {
        guard formatVersion == currentFormatVersion else {
            throw KeyEnvelopeError.unsupportedFormatVersion(formatVersion)
        }
        guard wrappedDEK.nonce.count == nonceByteCount else {
            throw KeyEnvelopeError.malformedEnvelope("nonce must be \(nonceByteCount) bytes")
        }
        guard wrappedDEK.ciphertext.count == dekByteCount else {
            throw KeyEnvelopeError.malformedEnvelope("wrapped DEK must be \(dekByteCount) bytes")
        }
        guard wrappedDEK.tag.count == tagByteCount else {
            throw KeyEnvelopeError.malformedEnvelope("tag must be \(tagByteCount) bytes")
        }
    }

    public func encodedJSON() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try encoder.encode(self)
    }

    public static func decoded(from data: Data) throws -> KeyEnvelope {
        try JSONDecoder().decode(KeyEnvelope.self, from: data)
    }
}

/// Creates and unwraps ``KeyEnvelope`` values.
///
/// Flow: PBKDF2-HMAC-SHA256(passphrase, random salt, versioned iterations) -> KEK,
/// then AES-GCM wraps a freshly generated random 256-bit DEK.
public struct KeyEnvelopeService: Sendable {
    public init() {}

    public static func calibratedIterations(targetMilliseconds: UInt64 = 300) throws -> Int {
        let parameters = try PBKDF2Parameters(iterations: PBKDF2Parameters.minimumIterations,
                                               salt: randomBytes(count: PBKDF2Parameters.saltLength))
        let start = DispatchTime.now().uptimeNanoseconds
        _ = try deriveKeyEncryptionKey(passphrase: "Abacus local KDF calibration", parameters: parameters)
        let elapsed = max(1, DispatchTime.now().uptimeNanoseconds - start)
        let target = min(targetMilliseconds, 1000) * 1_000_000
        let estimate = UInt64(PBKDF2Parameters.minimumIterations) * target / elapsed
        return max(PBKDF2Parameters.minimumIterations, min(PBKDF2Parameters.maximumIterations, Int(min(estimate, 2_000_000))))
    }

    /// Builds a new envelope and returns the random DEK it protects.
    public func createEnvelope(
        passphrase: String,
        iterations: Int = PBKDF2Parameters.defaultIterations,
        now: Date = Date()
    ) throws -> (envelope: KeyEnvelope, dek: SymmetricKey) {
        let dek = SymmetricKey(size: .bits256)
        return (try wrapDEK(dek, passphrase: passphrase, iterations: iterations, now: now), dek)
    }

    public func wrapDEK(_ dek: SymmetricKey, passphrase: String,
                        iterations: Int = PBKDF2Parameters.defaultIterations,
                        now: Date = Date()) throws -> KeyEnvelope {
        guard dek.bitCount == 256 else { throw KeyEnvelopeError.invalidKeyLength(actual: dek.bitCount / 8, expected: 32) }
        let salt = try Self.randomBytes(count: PBKDF2Parameters.saltLength)
        let parameters = try PBKDF2Parameters(iterations: iterations, salt: salt)
        let dekData = dek.withUnsafeBytes { Data($0) }
        let kek = try Self.deriveKeyEncryptionKey(passphrase: passphrase, parameters: parameters)
        let sealed = try AES.GCM.seal(dekData, using: kek)
        let wrapped = AESGCMWrappedKey(
            nonce: sealed.nonce.withUnsafeBytes { Data($0) },
            ciphertext: sealed.ciphertext,
            tag: sealed.tag
        )
        let envelope = try KeyEnvelope(
            formatVersion: KeyEnvelope.currentFormatVersion,
            kdf: parameters,
            wrappedDEK: wrapped,
            createdAtEpochSeconds: Int64(now.timeIntervalSince1970)
        )
        return envelope
    }

    /// Recovers the DEK. Throws ``KeyEnvelopeError/authenticationFailed`` for a
    /// wrong passphrase or a tampered envelope.
    public func unwrapDEK(passphrase: String, envelope: KeyEnvelope) throws -> SymmetricKey {
        let kek = try Self.deriveKeyEncryptionKey(passphrase: passphrase, parameters: envelope.kdf)
        do {
            let nonce = try AES.GCM.Nonce(data: envelope.wrappedDEK.nonce)
            let box = try AES.GCM.SealedBox(
                nonce: nonce,
                ciphertext: envelope.wrappedDEK.ciphertext,
                tag: envelope.wrappedDEK.tag
            )
            let dekData = try AES.GCM.open(box, using: kek)
            return SymmetricKey(data: dekData)
        } catch {
            throw KeyEnvelopeError.authenticationFailed
        }
    }

    // MARK: - Internals

    static func deriveKeyEncryptionKey(passphrase: String, parameters: PBKDF2Parameters) throws -> SymmetricKey {
        guard !passphrase.isEmpty else { throw KeyEnvelopeError.emptyPassphrase }
        var derived = [UInt8](repeating: 0, count: parameters.keyLength)
        var passwordBytes = Array(passphrase.utf8)
        defer { for index in passwordBytes.indices { passwordBytes[index] = 0 } }
        let status: Int32 = derived.withUnsafeMutableBufferPointer { derivedBuffer in
            parameters.salt.withUnsafeBytes { saltBuffer in
                passwordBytes.withUnsafeBufferPointer { passwordBuffer in
                    CCKeyDerivationPBKDF(
                        CCPBKDFAlgorithm(kCCPBKDF2),
                        passwordBuffer.baseAddress.map { UnsafeRawPointer($0).assumingMemoryBound(to: Int8.self) },
                        passwordBytes.count,
                        saltBuffer.bindMemory(to: UInt8.self).baseAddress,
                        parameters.salt.count,
                        CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256),
                        UInt32(parameters.iterations),
                        derivedBuffer.baseAddress,
                        parameters.keyLength
                    )
                }
            }
        }
        guard status == kCCSuccess else {
            throw KeyEnvelopeError.keyDerivationFailed(status)
        }
        let key = SymmetricKey(data: Data(derived))
        for index in derived.indices { derived[index] = 0 }
        return key
    }

    static func randomBytes(count: Int) throws -> Data {
        var bytes = [UInt8](repeating: 0, count: count)
        var generator = SystemRandomNumberGenerator()
        for index in bytes.indices {
            bytes[index] = UInt8.random(in: .min ... .max, using: &generator)
        }
        guard bytes.count == count else { throw KeyEnvelopeError.randomGenerationFailed }
        return Data(bytes)
    }
}

/// Loads and saves the envelope **outside** the database file.
public struct KeyEnvelopeFileStore: Sendable {
    public init() {}

    public func save(_ envelope: KeyEnvelope, to url: URL) throws {
        do {
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            let data = try envelope.encodedJSON()
            try data.write(to: url, options: [.atomic])
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        } catch {
            throw InfrastructureError.envelopeIOFailed("write \(url.path): \(error)")
        }
    }

    public func load(from url: URL) throws -> KeyEnvelope {
        do {
            let data = try Data(contentsOf: url)
            return try KeyEnvelope.decoded(from: data)
        } catch {
            throw InfrastructureError.envelopeIOFailed("read \(url.path): \(error)")
        }
    }
}
