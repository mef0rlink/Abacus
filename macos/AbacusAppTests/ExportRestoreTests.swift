import Foundation
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif

@Suite("P0 加密导出与恢复闭环", .serialized)
struct ExportRestoreTests {
    @Test("sqlcipher_export 快照：错误目标密码拒绝、正确密码恢复 schema 与 user_version")
    func exportRoundTrip() throws {
        let directory = try P0TestSupport.makeArtifactsDirectory("export")
        let sourcePath = directory.appendingPathComponent("source.db").path
        let snapshotPath = directory.appendingPathComponent("snapshot.db").path
        let sourcePassphrase = "source-passphrase"
        let snapshotPassphrase = "snapshot-passphrase"

        let source = try SQLCipherDatabase.open(path: sourcePath, passphrase: sourcePassphrase)
        try source.setJournalMode("WAL")
        try source.createP0ProbeSchema()
        try source.setUserVersion(7)
        for index in 0..<3 {
            try source.insertProbe(label: "row-\(index)", amountCents: Int64(100 + index))
        }

        let before = try ConsistentExportService.fingerprint(of: source)
        #expect(before.userVersion == 7)
        #expect(before.probeCount == 3)
        #expect(before.schemaStatements.contains { $0.contains("p0_probe") })

        let restoredFingerprint = try ConsistentExportService.export(
            source: source,
            to: snapshotPath,
            destinationPassphrase: snapshotPassphrase
        )
        #expect(restoredFingerprint == before)

        // Wrong destination passphrase must be rejected.
        #expect(throws: InfrastructureError.self) {
            _ = try ConsistentExportService.readFingerprint(
                snapshotPath: snapshotPath,
                passphrase: "wrong-snapshot-passphrase"
            )
        }

        // Correct destination passphrase restores schema, user_version and rows.
        let reopened = try ConsistentExportService.readFingerprint(
            snapshotPath: snapshotPath,
            passphrase: snapshotPassphrase
        )
        #expect(reopened == before)
        #expect(reopened.userVersion == 7)
        #expect(reopened.probeLabels == ["row-0", "row-1", "row-2"])

        // The encrypted snapshot contains no plaintext row labels.
        let marker = Data("row-0".utf8)
        let snapshotScan = PlaintextScanner.scanFile(atPath: snapshotPath, marker: marker)
        print("[P0] snapshot plaintext hits=\(snapshotScan.matchCount)")
        #expect(snapshotScan.matchCount == 0)

        // Export must refuse to overwrite an existing destination.
        #expect(throws: InfrastructureError.exportDestinationExists(snapshotPath)) {
            _ = try ConsistentExportService.export(
                source: source,
                to: snapshotPath,
                destinationPassphrase: snapshotPassphrase
            )
        }
    }
}
