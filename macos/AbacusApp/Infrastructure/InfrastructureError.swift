import Foundation

/// Errors raised by the app-target Infrastructure adapters.
///
/// These are deliberately string-bearing and `Equatable` so tests can assert on
/// them without depending on GRDB error types.
public enum InfrastructureError: Error, Equatable, Sendable {
    /// `PRAGMA cipher_version` was empty: the process is not linked against SQLCipher.
    case sqlCipherUnavailable
    /// Opening (or first-reading) the encrypted database failed. Usually a wrong passphrase.
    case databaseOpenFailed(String)
    /// The export refused to overwrite an existing destination file.
    case exportDestinationExists(String)
    /// `ATTACH` / `sqlcipher_export` / `DETACH` failed.
    case exportFailed(String)
    /// The exported snapshot did not match the source fingerprint.
    case exportVerificationFailed(String)
    /// Writing or reading the out-of-database key envelope failed.
    case envelopeIOFailed(String)
    /// A persisted ledger row could not be decoded into a domain value.
    case ledgerDataCorrupt(String)
}
