import CryptoKit
import Darwin
import Foundation

public struct LedgerGeneration: Codable, Sendable, Equatable {
    public let id: String
    public let previousID: String?
    public init(id: String, previousID: String? = nil) { self.id = id; self.previousID = previousID }
}

public enum GenerationFaultPoint: String, Sendable {
    case snapshotExported, generationValidated, beforePointerSwitch, afterPointerSwitch, afterReopen
}

public struct GenerationStore: Sendable {
    public let paths: LedgerPaths
    public init(paths: LedgerPaths) { self.paths = paths }
    public var pointerURL: URL { paths.root.appendingPathComponent("current-generation.json") }

    public func current() throws -> LedgerGeneration? {
        guard FileManager.default.fileExists(atPath: pointerURL.path) else { return nil }
        do {
            let data = try Data(contentsOf: pointerURL)
            guard data.count < 4096 else { throw SecurityServiceError.invalidGeneration }
            let generation = try JSONDecoder().decode(LedgerGeneration.self, from: data)
            guard UUID(uuidString: generation.id) != nil,
                  generation.previousID.map({ UUID(uuidString: $0) != nil }) ?? true,
                  FileManager.default.fileExists(atPath: directory(generation.id).appendingPathComponent("ledger.db").path),
                  FileManager.default.fileExists(atPath: directory(generation.id).appendingPathComponent("security-envelope.json").path)
            else { throw SecurityServiceError.invalidGeneration }
            return generation
        } catch { throw SecurityServiceError.invalidGeneration }
    }

    public func directory(_ id: String) -> URL {
        paths.root.appendingPathComponent("generations", isDirectory: true).appendingPathComponent(id, isDirectory: true)
    }

    public func createDirectory(id: String) throws -> URL {
        guard UUID(uuidString: id) != nil else { throw SecurityServiceError.invalidGeneration }
        let result = directory(id)
        guard !FileManager.default.fileExists(atPath: result.path) else { throw SecurityServiceError.invalidGeneration }
        try DurableFile.privateDirectory(result)
        return result
    }

    public func envelope(for generation: LedgerGeneration) throws -> SecurityEnvelope {
        let url = directory(generation.id).appendingPathComponent("security-envelope.json")
        let data = try Data(contentsOf: url)
        guard data.count < 64 * 1024 else { throw SecurityServiceError.unsupportedEnvelope }
        let envelope = try JSONDecoder().decode(SecurityEnvelope.self, from: data)
        try envelope.validate()
        guard envelope.generationID == generation.id else { throw SecurityServiceError.invalidGeneration }
        return envelope
    }

    public func saveEnvelope(_ envelope: SecurityEnvelope) throws {
        try envelope.validate()
        try DurableFile.write(JSONEncoder().encode(envelope), to: directory(envelope.generationID).appendingPathComponent("security-envelope.json"))
    }

    public func activate(_ generation: LedgerGeneration) throws {
        guard UUID(uuidString: generation.id) != nil else { throw SecurityServiceError.invalidGeneration }
        try DurableFile.sync(directory(generation.id).appendingPathComponent("ledger.db"))
        try DurableFile.sync(directory(generation.id).appendingPathComponent("security-envelope.json"))
        try DurableFile.syncDirectory(directory(generation.id))
        try DurableFile.syncDirectory(directory(generation.id).deletingLastPathComponent())
        try DurableFile.write(JSONEncoder().encode(generation), to: pointerURL)
    }
}

enum DurableFile {
    static func privateDirectory(_ url: URL) throws {
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
    }

    static func write(_ data: Data, to url: URL) throws {
        try privateDirectory(url.deletingLastPathComponent())
        let temporary = url.deletingLastPathComponent().appendingPathComponent(".pending-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temporary) }
        guard FileManager.default.createFile(atPath: temporary.path, contents: data, attributes: [.posixPermissions: 0o600]) else {
            throw SecurityServiceError.ioFailure
        }
        try sync(temporary)
        try replace(temporary, with: url)
    }

    static func replace(_ temporary: URL, with destination: URL) throws {
        guard rename(temporary.path, destination.path) == 0 else { throw SecurityServiceError.ioFailure }
        try syncDirectory(destination.deletingLastPathComponent())
    }

    static func sync(_ url: URL) throws {
        let descriptor = open(url.path, O_RDONLY)
        guard descriptor >= 0 else { throw SecurityServiceError.ioFailure }
        defer { Darwin.close(descriptor) }
        guard fsync(descriptor) == 0 else { throw SecurityServiceError.ioFailure }
        if fcntl(descriptor, F_FULLFSYNC) != 0, errno != EINVAL, errno != ENOTSUP {
            throw SecurityServiceError.ioFailure
        }
    }

    static func syncDirectory(_ url: URL) throws {
        let descriptor = open(url.path, O_RDONLY)
        guard descriptor >= 0 else { throw SecurityServiceError.ioFailure }
        defer { Darwin.close(descriptor) }
        guard fsync(descriptor) == 0 else { throw SecurityServiceError.ioFailure }
    }
}
