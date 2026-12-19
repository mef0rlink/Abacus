import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// The self-use package deliberately uses an application-enforced biometric gate.
/// Its file-keychain item has no OS-enforced biometric access control.
public enum BiometricKeyProtection: Sendable {
    case systemProtected
    case applicationGate

    public static var packageDefault: Self {
        #if ABACUS_LOCAL_SELF_USE
        .applicationGate
        #else
        .systemProtected
        #endif
    }
}

@MainActor protocol BiometricAuthenticating: AnyObject {
    var available: Bool { get }
    var context: LAContext? { get }
    var isAuthenticated: Bool { get }
    var domainState: Data? { get }
    func authenticate() async throws
    func invalidate()
}

@MainActor private final class SystemBiometricAuthentication: BiometricAuthenticating {
    private(set) var context: LAContext?
    private(set) var isAuthenticated = false
    var available: Bool {
        let candidate = LAContext()
        return candidate.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
            && candidate.biometryType == .touchID
    }
    var domainState: Data? { context?.domainState.biometry.stateHash }
    func authenticate() async throws {
        invalidate()
        let current = LAContext()
        current.localizedCancelTitle = "使用密码"
        current.localizedFallbackTitle = "使用应用密码"
        context = current
        guard current.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil),
              current.biometryType == .touchID else { throw SecurityServiceError.biometricUnavailable }
        let failure: LAError.Code? = await withCheckedContinuation { continuation in
            current.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: "解锁 Abacus 账本") { success, error in
                continuation.resume(returning: success ? nil : (error as? LAError)?.code ?? .authenticationFailed)
            }
        }
        guard context === current else { throw SecurityServiceError.operationCancelled }
        if let failure {
            switch failure {
            case .authenticationFailed: throw SecurityServiceError.biometricAuthenticationFailed
            case .biometryLockout, .biometryNotAvailable, .biometryNotEnrolled: throw SecurityServiceError.biometricUnavailable
            default: throw SecurityServiceError.operationCancelled
            }
        }
        isAuthenticated = true
    }
    func invalidate() {
        context?.invalidate()
        context = nil
        isAuthenticated = false
    }
}

@MainActor
public protocol LocalCredentialStoring: AnyObject {
    var biometricAvailable: Bool { get }
    func authenticateBiometrics() async throws
    func bindBiometric(_ key: SymmetricKey, generation: String) throws
    func biometricKey(generation: String) async throws -> SymmetricKey
    func invalidate()
    func set(_ data: Data?, account: String) throws
    func data(account: String) throws -> Data?
}

@MainActor
public final class LocalKeychain: LocalCredentialStoring {
    private let service: String
    private let protection: BiometricKeyProtection
    private let authentication: any BiometricAuthenticating
    private var authenticationEpoch = 0

    private struct LocalBiometricRecord: Codable {
        let version: Int
        let generation: String
        let key: Data
        let domainState: Data
    }

    public convenience init(namespace: String, protection: BiometricKeyProtection = .packageDefault) {
        self.init(namespace: namespace, protection: protection, authentication: SystemBiometricAuthentication())
    }

    init(namespace: String, protection: BiometricKeyProtection, authentication: any BiometricAuthenticating) {
        service = "com.abacus.security." + SHA256.hash(data: Data(namespace.utf8)).map { String(format: "%02x", $0) }.joined()
        self.protection = protection
        self.authentication = authentication
    }

    public var biometricAvailable: Bool { authentication.available }

    public func bindBiometric(_ key: SymmetricKey, generation: String) throws {
        guard biometricAvailable else { throw SecurityServiceError.biometricUnavailable }
        guard authentication.isAuthenticated else { throw SecurityServiceError.operationCancelled }
        if protection == .applicationGate {
            guard let state = authentication.domainState, !state.isEmpty else {
                throw SecurityServiceError.biometricUnavailable
            }
            let record = LocalBiometricRecord(version: 1, generation: generation,
                key: key.withUnsafeBytes { Data($0) }, domainState: state)
            try set(JSONEncoder().encode(record), account: "biometric-" + generation)
            try set(Data([1]), account: "biometric-enrolled-" + generation)
            return
        }
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                                                          .biometryCurrentSet, &error) else {
            throw SecurityServiceError.biometricUnavailable
        }
        try setProtected(key.withUnsafeBytes { Data($0) }, account: "biometric-" + generation, access: access)
        try set(Data([1]), account: "biometric-enrolled-" + generation)
    }

    public func authenticateBiometrics() async throws {
        invalidate()
        let token = authenticationEpoch
        try await authentication.authenticate()
        guard token == authenticationEpoch, authentication.isAuthenticated else {
            throw SecurityServiceError.operationCancelled
        }
    }

    public func biometricKey(generation: String) async throws -> SymmetricKey {
        try await authenticateBiometrics()
        guard authentication.isAuthenticated, let current = authentication.context else {
            throw SecurityServiceError.operationCancelled
        }
        var query = baseQuery(account: "biometric-" + generation, biometric: true)
        current.interactionNotAllowed = true
        query[kSecUseAuthenticationContext as String] = current
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess, let data = result as? Data else {
            throw SecurityServiceError.biometricUnavailable
        }
        if protection == .applicationGate {
            guard let record = try? JSONDecoder().decode(LocalBiometricRecord.self, from: data),
                  record.version == 1, record.generation == generation, record.key.count == 32,
                  !record.domainState.isEmpty, record.domainState == authentication.domainState else {
                throw SecurityServiceError.biometricUnavailable
            }
            return SymmetricKey(data: record.key)
        }
        guard data.count == 32 else { throw SecurityServiceError.biometricUnavailable }
        return SymmetricKey(data: data)
    }

    public func invalidate() {
        authenticationEpoch += 1
        authentication.invalidate()
    }

    public func set(_ data: Data?, account: String) throws { try setProtected(data, account: account, access: nil) }

    private func setProtected(_ data: Data?, account: String, access: SecAccessControl?) throws {
        let query = baseQuery(account: account, biometric: access != nil)
        let deletion = SecItemDelete(query as CFDictionary)
        guard deletion == errSecSuccess || deletion == errSecItemNotFound else {
            throw SecurityServiceError.keychain(deletion)
        }
        guard let data else { return }
        var attributes = query
        attributes[kSecValueData as String] = data
        if let access {
            attributes[kSecAttrAccessControl as String] = access
        } else {
            attributes[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        }
        let status = SecItemAdd(attributes as CFDictionary, nil)
        guard status == errSecSuccess else { throw SecurityServiceError.keychain(status) }
    }

    public func data(account: String) throws -> Data? {
        var query = baseQuery(account: account)
        query[kSecReturnData as String] = true
        let context = LAContext()
        context.interactionNotAllowed = true
        query[kSecUseAuthenticationContext as String] = context
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else { throw SecurityServiceError.keychain(status) }
        return data
    }

    public func removeGeneration(_ generation: String) {
        try? removeBiometricKey(generation: generation)
        try? set(nil, account: "biometric-enrolled-" + generation)
        try? set(nil, account: "automatic-" + generation)
    }

    public func removeBiometricKey(generation: String) throws {
        invalidate()
        let status = SecItemDelete(baseQuery(account: "biometric-" + generation, biometric: true) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw SecurityServiceError.keychain(status) }
    }

    private func baseQuery(account: String, biometric: Bool = false) -> [String: Any] {
        let storedAccount = protection == .applicationGate && account.hasPrefix("biometric-") ? "local-" + account : account
        var query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
                                   kSecAttrAccount as String: storedAccount, kSecAttrSynchronizable as String: false]
        if biometric && protection == .systemProtected { query[kSecUseDataProtectionKeychain as String] = true }
        return query
    }
}
