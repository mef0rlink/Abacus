import CryptoKit
import Foundation
import Security

public enum SecurityServiceError: Error, Sendable, LocalizedError {
    case invalidRecoveryKey
    case passwordTooShort
    case recoveryConfirmationRequired
    case unsupportedEnvelope
    case keychain(OSStatus)
    case biometricUnavailable
    case biometricAuthenticationFailed
    case invalidGeneration
    case invalidBackup
    case unsupportedSchema(Int)
    case validationFailed
    case backupCredentialsRequired
    case directoryUnavailable
    case operationCancelled
    case ioFailure

    public var errorDescription: String? {
        switch self {
        case .invalidRecoveryKey: "恢复密钥格式或校验码不正确"
        case .passwordTooShort: "密码至少需要 8 个字符"
        case .recoveryConfirmationRequired: "请先保存并确认恢复密钥"
        case .unsupportedEnvelope: "安全信封版本不受支持"
        case .keychain: "无法访问本机钥匙串，请重新授权"
        case .biometricUnavailable: "Touch ID 不可用，请使用密码或恢复密钥"
        case .biometricAuthenticationFailed: "指纹认证未通过，请重试或使用应用密码"
        case .invalidGeneration: "账本代指针损坏，未打开数据库"
        case .invalidBackup: "备份损坏、被修改或密码不正确"
        case .unsupportedSchema: "此账本版本不兼容，无法降级打开"
        case .validationFailed: "账本完整性校验失败"
        case .backupCredentialsRequired: "请设置专用备份密码并选择目录"
        case .directoryUnavailable: "备份目录不可用，请重新选择或连接存储设备"
        case .operationCancelled: "操作已取消，账本保持锁定"
        case .ioFailure: "文件写入失败，原账本和已有备份已保留"
        }
    }
}

public struct RecoveryKey: Sendable, Equatable {
    private static let alphabet = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567")
    private let bytes: Data

    public init() throws { bytes = try KeyEnvelopeService.randomBytes(count: 32) }

    public init(formatted: String) throws {
        let raw = formatted.uppercased().filter { !$0.isWhitespace && $0 != "-" }
        guard raw.count == 58 else { throw SecurityServiceError.invalidRecoveryKey }
        var accumulator: UInt32 = 0
        var bits = 0
        var decoded = Data()
        for character in raw {
            guard let value = Self.alphabet.firstIndex(of: character) else {
                throw SecurityServiceError.invalidRecoveryKey
            }
            accumulator = (accumulator << 5) | UInt32(value)
            bits += 5
            if bits >= 8 {
                bits -= 8
                decoded.append(UInt8((accumulator >> bits) & 255))
            }
        }
        guard decoded.count == 36, accumulator & ((1 << bits) - 1) == 0 else {
            throw SecurityServiceError.invalidRecoveryKey
        }
        let key = Data(decoded.prefix(32))
        guard Data(SHA256.hash(data: key).prefix(4)) == decoded.suffix(4) else {
            throw SecurityServiceError.invalidRecoveryKey
        }
        bytes = key
    }

    public var formatted: String {
        let input = bytes + Data(SHA256.hash(data: bytes).prefix(4))
        var accumulator: UInt32 = 0
        var bits = 0
        var output = [Character]()
        for byte in input {
            accumulator = (accumulator << 8) | UInt32(byte)
            bits += 8
            while bits >= 5 {
                bits -= 5
                output.append(Self.alphabet[Int((accumulator >> bits) & 31)])
            }
        }
        if bits > 0 { output.append(Self.alphabet[Int((accumulator << (5 - bits)) & 31)]) }
        return stride(from: 0, to: output.count, by: 5).map {
            String(output[$0..<min($0 + 5, output.count)])
        }.joined(separator: "-")
    }

    fileprivate func wrappingKey(salt: Data) -> SymmetricKey {
        HKDF<SHA256>.deriveKey(inputKeyMaterial: SymmetricKey(data: bytes), salt: salt,
                              info: Data("Abacus recovery DEK v1".utf8), outputByteCount: 32)
    }
}

public struct SecurityEnvelope: Codable, Sendable {
    public let formatVersion: Int
    public let generationID: String
    public let password: KeyEnvelope
    public let recoverySalt: Data
    public let recoveryWrappedDEK: Data

    public static func create(dek: SymmetricKey, password: String, recovery: RecoveryKey,
                              generationID: String, now: Date = Date()) throws -> SecurityEnvelope {
        guard password.count >= 8 else { throw SecurityServiceError.passwordTooShort }
        let salt = try KeyEnvelopeService.randomBytes(count: 32)
        let wrapped = try AES.GCM.seal(dek.withUnsafeBytes { Data($0) }, using: recovery.wrappingKey(salt: salt),
                                       authenticating: Data("Abacus recovery envelope v1".utf8))
        return SecurityEnvelope(formatVersion: 2, generationID: generationID,
            password: try KeyEnvelopeService().wrapDEK(dek, passphrase: password,
                iterations: KeyEnvelopeService.calibratedIterations(), now: now),
            recoverySalt: salt, recoveryWrappedDEK: wrapped.combined!)
    }

    public func validate() throws {
        guard formatVersion == 2, UUID(uuidString: generationID) != nil,
              recoverySalt.count == 32, recoveryWrappedDEK.count == 60 else {
            throw SecurityServiceError.unsupportedEnvelope
        }
    }

    public func unwrap(password: String) throws -> SymmetricKey {
        try validate()
        return try KeyEnvelopeService().unwrapDEK(passphrase: password, envelope: self.password)
    }

    public func unwrap(recovery: RecoveryKey) throws -> SymmetricKey {
        try validate()
        do {
            let data = try AES.GCM.open(AES.GCM.SealedBox(combined: recoveryWrappedDEK),
                using: recovery.wrappingKey(salt: recoverySalt), authenticating: Data("Abacus recovery envelope v1".utf8))
            guard data.count == 32 else { throw SecurityServiceError.invalidRecoveryKey }
            return SymmetricKey(data: data)
        } catch { throw SecurityServiceError.invalidRecoveryKey }
    }

    public func reassigned(to generation: String) -> SecurityEnvelope {
        SecurityEnvelope(formatVersion: formatVersion, generationID: generation, password: password,
                         recoverySalt: recoverySalt, recoveryWrappedDEK: recoveryWrappedDEK)
    }
}
