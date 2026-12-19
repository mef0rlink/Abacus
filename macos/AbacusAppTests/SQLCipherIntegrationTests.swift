import Foundation
import GRDB
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif

@Suite("P0 真实 SQLCipher", .serialized)
struct SQLCipherIntegrationTests {
    @Test("cipher_version 非空，且证明不是系统 SQLite")
    func cipherVersionProvesSQLCipher() throws {
        let directory = try P0TestSupport.makeArtifactsDirectory("sqlcipher-identity")
        let databasePath = directory.appendingPathComponent("ledger.db").path
        let database = try SQLCipherDatabase.open(path: databasePath, passphrase: "identity-pass")

        let version = try database.cipherVersion()
        let provider = try database.cipherProvider()
        let providerVersion = try database.cipherProviderVersion()
        let sqliteVersion = try database.sqliteVersion()
        let compileOptions = try database.compileOptions()

        print("[P0] cipher_version=\(version)")
        print("[P0] cipher_provider=\(provider ?? "nil")")
        print("[P0] cipher_provider_version=\(providerVersion ?? "nil")")
        print("[P0] sqlite_version=\(sqliteVersion ?? "nil")")
        print("[P0] compile_options=\(compileOptions.joined(separator: ","))")

        #expect(!version.isEmpty)
        #expect(provider?.isEmpty == false)
        #expect(sqliteVersion?.isEmpty == false)
        // SQLCipher 4.x advertises the exact compile option HAS_CODEC; system SQLite does not.
        #expect(compileOptions.contains("HAS_CODEC"))

        // Non-empty cipher metadata plus a rejected wrong key together rule out a
        // system-SQLite shell that simply reports a version string.
        try database.createP0ProbeSchema()
        try database.insertProbe(label: "identity-row", amountCents: 1)
        #expect(throws: InfrastructureError.self) {
            _ = try SQLCipherDatabase.open(path: databasePath, passphrase: "definitely-wrong-passphrase")
        }
    }

    @Test("错误密钥无法打开真实文件型加密库")
    func wrongKeyCannotOpen() throws {
        let directory = try P0TestSupport.makeArtifactsDirectory("wrong-key")
        let databasePath = directory.appendingPathComponent("ledger.db").path

        let database = try SQLCipherDatabase.open(path: databasePath, passphrase: "correct-passphrase")
        try database.createP0ProbeSchema()
        try database.insertProbe(label: "secret-row", amountCents: 123)
        #expect(try database.probeCount() == 1)

        #expect(throws: InfrastructureError.self) {
            _ = try SQLCipherDatabase.open(path: databasePath, passphrase: "wrong-passphrase")
        }
    }

    @Test("加密库、WAL、SHM、journal 与临时目录对账目明文零命中，正对照有效")
    func noLedgerPlaintextAtRest() throws {
        let directory = try P0TestSupport.makeArtifactsDirectory("plaintext-scan")
        let canary = P0TestSupport.uniqueCanary("ledger")
        let marker = Data(canary.utf8)
        let databasePath = directory.appendingPathComponent("ledger.db").path

        let database = try SQLCipherDatabase.open(path: databasePath, passphrase: "scan-passphrase")
        try database.setJournalMode("WAL")
        #expect(try database.journalMode()?.lowercased() == "wal")
        try database.createP0ProbeSchema()
        try database.insertProbe(label: canary, amountCents: 3_800)

        // Scan while the connection is open so -wal/-shm exist.
        let databaseScan = PlaintextScanner.scanFile(atPath: databasePath, marker: marker)
        let walScan = PlaintextScanner.scanFile(atPath: databasePath + "-wal", marker: marker)
        let shmScan = PlaintextScanner.scanFile(atPath: databasePath + "-shm", marker: marker)

        // Force a rollback journal file by writing inside an uncommitted transaction.
        let journalPath = directory.appendingPathComponent("journal.db").path
        let journalDatabase = try SQLCipherDatabase.open(path: journalPath, passphrase: "journal-passphrase")
        try journalDatabase.setJournalMode("DELETE")
        try journalDatabase.createP0ProbeSchema()
        var journalScan = FileScanResult(path: journalPath + "-journal", existed: false, matchCount: 0)
        try journalDatabase.dbQueue.writeWithoutTransaction { db in
            try db.beginTransaction(.immediate)
            try db.execute(
                sql: "INSERT INTO p0_probe (label, amount_cents) VALUES (?, ?)",
                arguments: [canary, 999]
            )
            journalScan = PlaintextScanner.scanFile(atPath: journalPath + "-journal", marker: marker)
            try db.rollback()
        }

        let tempScans = PlaintextScanner.scanDirectory(atPath: directory.path, marker: marker)

        // Positive control: the scanner must find the marker in a plaintext file.
        let controlPath = directory.appendingPathComponent("plaintext-control.txt").path
        try Data("positive-control \(canary) positive-control".utf8).write(to: URL(fileURLWithPath: controlPath))
        let controlScan = PlaintextScanner.scanFile(atPath: controlPath, marker: marker)

        let tempHits = tempScans.reduce(0) { $0 + $1.matchCount }
        print("[P0] scan hits: db=\(databaseScan.matchCount) wal=\(walScan.matchCount) shm=\(shmScan.matchCount) journal=\(journalScan.matchCount) tempDir=\(tempHits)")
        print("[P0] artifacts existed: db=\(databaseScan.existed) wal=\(walScan.existed) shm=\(shmScan.existed) journal=\(journalScan.existed)")
        print("[P0] positive control hits=\(controlScan.matchCount)")

        #expect(databaseScan.matchCount == 0)
        #expect(walScan.matchCount == 0)
        #expect(shmScan.matchCount == 0)
        #expect(journalScan.matchCount == 0)
        #expect(tempScans.allSatisfy { !$0.hasHit })
        #expect(controlScan.matchCount >= 1, "扫描器正对照必须命中，否则零命中无意义")
        // 只有四类文件都真实存在，零命中才是“扫描过且未命中”，而不是“文件缺失”的假阴性。
        #expect(databaseScan.existed, "db 文件必须真实存在")
        #expect(walScan.existed, "WAL 文件必须真实存在")
        #expect(shmScan.existed, "SHM 文件必须真实存在")
        #expect(journalScan.existed, "journal 文件必须真实存在")
    }
}
