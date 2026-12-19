import Foundation
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif

@Suite("P0 版本化密钥信封")
struct KeyEnvelopeTests {
    private let passphrase = "correct horse battery staple"

    @Test("创建信封并解出同一 256-bit DEK")
    func createAndUnwrapRoundTrip() throws {
        let service = KeyEnvelopeService()
        let (envelope, dek) = try service.createEnvelope(passphrase: passphrase)

        #expect(envelope.formatVersion == KeyEnvelope.currentFormatVersion)
        #expect(envelope.kdf.algorithm == "PBKDF2-HMAC-SHA256")
        #expect(envelope.kdf.iterations == PBKDF2Parameters.defaultIterations)
        #expect(envelope.kdf.salt.count == PBKDF2Parameters.saltLength)
        #expect(envelope.wrappedDEK.nonce.count == KeyEnvelope.nonceByteCount)
        #expect(envelope.wrappedDEK.ciphertext.count == KeyEnvelope.dekByteCount)
        #expect(envelope.wrappedDEK.tag.count == KeyEnvelope.tagByteCount)

        let unwrapped = try service.unwrapDEK(passphrase: passphrase, envelope: envelope)
        let original = dek.withUnsafeBytes { Data($0) }
        let recovered = unwrapped.withUnsafeBytes { Data($0) }
        #expect(original == recovered)
        #expect(recovered.count == 32)
    }

    @Test("每次创建的 salt 与 DEK 都不同")
    func randomSaltAndDEK() throws {
        let service = KeyEnvelopeService()
        let first = try service.createEnvelope(passphrase: passphrase)
        let second = try service.createEnvelope(passphrase: passphrase)
        #expect(first.envelope.kdf.salt != second.envelope.kdf.salt)
        #expect(first.envelope.wrappedDEK.ciphertext != second.envelope.wrappedDEK.ciphertext)
    }

    @Test("错误密码被拒绝")
    func wrongPassphraseRejected() throws {
        let service = KeyEnvelopeService()
        let (envelope, _) = try service.createEnvelope(passphrase: passphrase)
        #expect(throws: KeyEnvelopeError.authenticationFailed) {
            _ = try service.unwrapDEK(passphrase: "wrong passphrase", envelope: envelope)
        }
    }

    @Test("篡改 wrapped DEK 被 AES-GCM 认证拒绝")
    func tamperedEnvelopeRejected() throws {
        let service = KeyEnvelopeService()
        let (envelope, _) = try service.createEnvelope(passphrase: passphrase)
        // CryptoKit returns the sealed ciphertext as a Data slice (startIndex != 0),
        // so normalize before indexing to avoid an out-of-bounds trap.
        var ciphertext = Data(envelope.wrappedDEK.ciphertext)
        ciphertext[0] ^= 0xFF
        let tampered = try KeyEnvelope(
            formatVersion: envelope.formatVersion,
            kdf: envelope.kdf,
            wrappedDEK: AESGCMWrappedKey(
                nonce: envelope.wrappedDEK.nonce,
                ciphertext: ciphertext,
                tag: envelope.wrappedDEK.tag
            ),
            createdAtEpochSeconds: envelope.createdAtEpochSeconds
        )
        #expect(throws: KeyEnvelopeError.authenticationFailed) {
            _ = try service.unwrapDEK(passphrase: passphrase, envelope: tampered)
        }
    }

    @Test("KDF 迭代次数与 salt 边界被强制执行")
    func kdfBoundsEnforced() {
        let salt = Data(repeating: 7, count: PBKDF2Parameters.saltLength)

        #expect(throws: KeyEnvelopeError.insufficientIterations(actual: 10, minimum: PBKDF2Parameters.minimumIterations)) {
            _ = try PBKDF2Parameters(iterations: 10, salt: salt)
        }
        #expect(throws: KeyEnvelopeError.excessiveIterations(actual: 9_999_999, maximum: PBKDF2Parameters.maximumIterations)) {
            _ = try PBKDF2Parameters(iterations: 9_999_999, salt: salt)
        }
        #expect(throws: KeyEnvelopeError.invalidSaltLength(actual: 4, minimum: PBKDF2Parameters.saltLength)) {
            _ = try PBKDF2Parameters(iterations: PBKDF2Parameters.defaultIterations, salt: Data(repeating: 1, count: 4))
        }
        #expect(throws: KeyEnvelopeError.invalidKeyLength(actual: 16, expected: PBKDF2Parameters.derivedKeyLength)) {
            _ = try PBKDF2Parameters(iterations: PBKDF2Parameters.defaultIterations, salt: salt, keyLength: 16)
        }
    }

    @Test("解析被篡改的 JSON 信封时重新校验：未知版本与过弱迭代被拒")
    func decodeRevalidatesBounds() throws {
        let service = KeyEnvelopeService()
        let (envelope, _) = try service.createEnvelope(passphrase: passphrase)
        let original = try envelope.encodedJSON()

        var versionObject = try #require(JSONSerialization.jsonObject(with: original) as? [String: Any])
        versionObject["formatVersion"] = 2
        let versionData = try JSONSerialization.data(withJSONObject: versionObject)
        #expect(throws: KeyEnvelopeError.unsupportedFormatVersion(2)) {
            _ = try KeyEnvelope.decoded(from: versionData)
        }

        var weakObject = try #require(JSONSerialization.jsonObject(with: original) as? [String: Any])
        var kdf = try #require(weakObject["kdf"] as? [String: Any])
        kdf["iterations"] = 1
        weakObject["kdf"] = kdf
        let weakData = try JSONSerialization.data(withJSONObject: weakObject)
        #expect(throws: KeyEnvelopeError.insufficientIterations(actual: 1, minimum: PBKDF2Parameters.minimumIterations)) {
            _ = try KeyEnvelope.decoded(from: weakData)
        }
    }

    @Test("信封只含密钥材料，不含密码或账目字段，且保存在库外独立文件")
    func envelopeContainsNoLedgerPlaintextAndLivesOutsideDatabase() throws {
        let directory = try P0TestSupport.makeArtifactsDirectory("envelope-store")
        let databaseURL = directory.appendingPathComponent("ledger.db")
        let envelopeURL = directory.appendingPathComponent("key-envelope.json")

        let service = KeyEnvelopeService()
        let (envelope, _) = try service.createEnvelope(passphrase: passphrase)
        try KeyEnvelopeFileStore().save(envelope, to: envelopeURL)

        #expect(databaseURL.path != envelopeURL.path)
        #expect(FileManager.default.fileExists(atPath: envelopeURL.path))
        #expect(try KeyEnvelopeFileStore().load(from: envelopeURL) == envelope)

        let json = try envelope.encodedJSON()
        let text = String(decoding: json, as: UTF8.self)
        #expect(!text.contains(passphrase))
        #expect(!text.contains("amount"))
        #expect(!text.contains("note"))
        #expect(!text.contains("category"))
        #expect(text.contains("\"formatVersion\""))
        #expect(text.contains("\"kdf\""))
        #expect(text.contains("\"wrappedDEK\""))

        // The envelope file must not be a SQLite database.
        let header = try Data(contentsOf: envelopeURL).prefix(16)
        #expect(!header.starts(with: Data("SQLite format 3".utf8)))
    }
}
