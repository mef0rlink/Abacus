import AbacusCore
import Foundation
import GRDB

/// Metadata-only writes to the already-encrypted ledger. Actual entries still
/// pass through LedgerCoordinator prepare/commit with a stable occurrence key.
public actor RecurringService: RecurringManaging {
    let database: SQLCipherDatabase
    let access: LedgerAccessGate
    private let writer: (any LedgerWriting)?
    private var processingTask: Task<RecurringProcessingResult, any Error>?

    public init(database: SQLCipherDatabase, access: LedgerAccessGate, writer: (any LedgerWriting)? = nil) {
        self.database = database; self.access = access
        self.writer = writer
    }

    public func rules() async throws -> [RecurringTemplate] {
        try await readRules(includePaused: false)
    }

    public func rulesIncludingPaused() async throws -> [RecurringTemplate] {
        try await readRules(includePaused: true)
    }

    private func readRules(includePaused: Bool) async throws -> [RecurringTemplate] {
        let session = try access.authorizeRead()
        let result = try await database.readAsync { db in
            try Row.fetchAll(db, sql: "SELECT template_json, is_enabled FROM recurring_rules WHERE (? = 1 OR is_enabled = 1) AND template_json IS NOT NULL ORDER BY name, id", arguments: [includePaused ? 1 : 0])
                .compactMap { row -> RecurringTemplate? in
                    guard let value: String = row["template_json"] else { return nil }
                    let rule = try JSONDecoder().decode(RecurringTemplate.self, from: Data(value.utf8))
                    // Older releases removed a reminder by disabling only the
                    // row, leaving enabled=true in JSON. Do not resurrect it.
                    let enabled: Bool = row["is_enabled"]
                    if !enabled && rule.enabled { return nil }
                    return rule
                }
        }
        try access.validateSession(session)
        return result
    }

    public func save(_ rule: RecurringTemplate, now: Date) async throws {
        // Finish an already-started occurrence before changing its template.
        if let processingTask { _ = try await processingTask.value }
        guard !rule.id.isEmpty, !rule.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              rule.amount.isPositive else { throw SecurityServiceError.validationFailed }
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        let json = String(decoding: try JSONEncoder().encode(rule), as: UTF8.self)
        let today = try LocalDate(date: now)
        try await database.writeAsync { db in
            let previousJSON = try String.fetchOne(db, sql: "SELECT template_json FROM recurring_rules WHERE id = ?", arguments: [rule.id])
            let previous = try previousJSON.map { try JSONDecoder().decode(RecurringTemplate.self, from: Data($0.utf8)) }
            let changedSchedule = previous != nil && (previous?.cadence != rule.cadence || previous?.startDate != rule.startDate)
            let resumed = previous?.enabled == false && rule.enabled
            let resetSchedule = changedSchedule || resumed
            let firstDate = resetSchedule ? try rule.firstOccurrence(onOrAfter: today) : rule.startDate
            let first = firstDate.startOfDay.timeIntervalSince1970
            try Self.reconcileConfirmed(db)
            if changedSchedule {
                // Confirmed occurrences retain their immutable operation key.
                try db.execute(sql: "DELETE FROM recurring_occurrences WHERE rule_id = ? AND status = 'pending'", arguments: [rule.id])
            }
            try db.execute(sql: """
                INSERT INTO recurring_rules (id, name, cadence, next_run_at, template_json, is_enabled)
                VALUES (?, ?, ?, ?, ?, ?)
                ON CONFLICT(id) DO UPDATE SET name = excluded.name, cadence = excluded.cadence,
                    template_json = excluded.template_json, is_enabled = excluded.is_enabled,
                    next_run_at = CASE WHEN ? = 1 THEN excluded.next_run_at ELSE recurring_rules.next_run_at END
                """, arguments: [rule.id, rule.name, rule.cadence.rawValue, first, json, rule.enabled ? 1 : 0, resetSchedule ? 1 : 0])
        }
    }

    public func delete(ruleID: String) async throws {
        if let processingTask { _ = try await processingTask.value }
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        try await database.writeAsync { db in
            try db.execute(sql: "UPDATE recurring_rules SET is_enabled = 0, template_json = NULL WHERE id = ?", arguments: [ruleID])
            // Keep the rule and occurrences for audit and existing FK references.
        }
    }

    /// Materializes elapsed dates once and advances next_run_at. The bounded loop
    /// avoids an unbounded launch after a very long absence; the next run resumes.
    public func materialize(now: Date) async throws -> [RecurringOccurrence] {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        let today = try LocalDate(date: now)
        return try await database.writeAsync { db in
            let rows = try Row.fetchAll(db, sql: "SELECT id, next_run_at, template_json FROM recurring_rules WHERE is_enabled = 1 AND template_json IS NOT NULL")
            for row in rows {
                let id: String = row["id"]
                guard let json: String = row["template_json"], let timestamp: Double = row["next_run_at"] else { continue }
                let rule = try JSONDecoder().decode(RecurringTemplate.self, from: Data(json.utf8))
                var due = try LocalDate(date: Date(timeIntervalSince1970: timestamp))
                var count = 0
                while due <= today && count < 366 {
                    let key = due.iso8601
                    try db.execute(sql: """
                        INSERT OR IGNORE INTO recurring_occurrences (id, rule_id, occurrence_key, due_local_date, status)
                        VALUES (?, ?, ?, ?, 'pending')
                        """, arguments: ["recurring-\(id)-\(key)", id, key, key])
                    due = try rule.next(after: due)
                    count += 1
                }
                try db.execute(sql: "UPDATE recurring_rules SET next_run_at = ? WHERE id = ?",
                               arguments: [due.startOfDay.timeIntervalSince1970, id])
            }
            try Self.reconcileConfirmed(db)
            return try Self.pendingRows(db)
        }
    }

    public func pending() async throws -> [RecurringOccurrence] {
        let session = try access.authorizeRead()
        let result = try await database.readAsync { db in try Self.pendingRows(db) }
        try access.validateSession(session)
        return result
    }

    public func draft(ruleID: String, on date: LocalDate) async throws -> QuickEntryDraft? {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        return try await database.writeAsync { db in
            guard let json = try String.fetchOne(db, sql: "SELECT template_json FROM recurring_rules WHERE id = ? AND is_enabled = 1", arguments: [ruleID]) else { return nil }
            let rule = try JSONDecoder().decode(RecurringTemplate.self, from: Data(json.utf8))
            let key = date.iso8601
            try db.execute(sql: """
                INSERT OR IGNORE INTO recurring_occurrences (id, rule_id, occurrence_key, due_local_date, status)
                VALUES (?, ?, ?, ?, 'pending')
                """, arguments: ["recurring-\(ruleID)-\(key)", ruleID, key, key])
            try Self.reconcileConfirmed(db)
            let status = try String.fetchOne(db, sql: "SELECT status FROM recurring_occurrences WHERE rule_id = ? AND occurrence_key = ?", arguments: [ruleID, key])
            return status == "pending" ? rule.draft(on: date) : nil
        }
    }

    public func confirm(ruleID: String, on date: LocalDate, transactionID: String) async throws {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        try await database.writeAsync { db in
            try db.execute(sql: """
                UPDATE recurring_occurrences SET status = 'confirmed', confirmed_transaction_id = ?
                WHERE rule_id = ? AND occurrence_key = ? AND status = 'pending'
                """, arguments: [transactionID, ruleID, date.iso8601])
        }
    }

    public func confirmedOccurrenceIDs() async throws -> Set<String> {
        let session = try access.authorizeRead()
        let result = try await database.readAsync { db in
            Set(try String.fetchAll(db, sql: "SELECT id FROM recurring_occurrences WHERE status = 'confirmed'"))
        }
        try access.validateSession(session)
        return result
    }

    /// Coalesce launch, timer and page requests. All financial writes still use
    /// the coordinator; metadata writes never hold a maintenance permit across it.
    public func processDue(now: Date) async throws -> RecurringProcessingResult {
        if let processingTask { return try await processingTask.value }
        let task = Task { try await self.processOccurrences(now: now) }
        processingTask = task
        defer { processingTask = nil }
        return try await task.value
    }

    private func processOccurrences(now: Date) async throws -> RecurringProcessingResult {
        let session = try access.authorizeRead()
        let occurrences = try await materialize(now: now)
        let templates = Dictionary(uniqueKeysWithValues: try await rules().map { ($0.id, $0) })
        var result = RecurringProcessingResult()
        for occurrence in occurrences {
            try access.validateSession(session)
            guard let rule = templates[occurrence.ruleID], rule.postingMode == .automatic else { continue }
            guard let writer else {
                result.failures[occurrence.id] = "自动入账服务不可用，请重新打开账本"
                continue
            }
            do {
                // Reconcile the commit/metadata crash gap before constructing a
                // new command whose recordedAt may differ from the original.
                guard let draft = try await draft(ruleID: rule.id, on: occurrence.dueDate) else { continue }
                let command = try draft.buildCommand(id: occurrence.id, recordedAt: now)
                var committed: CommitResult?
                for attempt in 0..<3 {
                    try access.validateSession(session)
                    let prepared = try await writer.prepare(command: command, idempotencyKey: occurrence.id)
                    try access.validateSession(session)
                    do {
                        committed = try await writer.commit(prepared, confirmation: .notConfirmed)
                        break
                    } catch let error as LedgerCoordinatorError {
                        if case .stalePlan = error, attempt < 2 { continue }
                        throw error
                    }
                }
                if let committed {
                    try await confirm(ruleID: rule.id, on: occurrence.dueDate, transactionID: occurrence.id)
                    if !committed.idempotentReplay { result.transactionIDs.append(occurrence.id) }
                }
            } catch {
                try access.validateSession(session)
                result.failures[occurrence.id] = LedgerUserError(error).message
            }
        }
        return result
    }

    private static func pendingRows(_ db: Database) throws -> [RecurringOccurrence] {
        try Row.fetchAll(db, sql: """
            SELECT o.id, o.rule_id, r.name, o.due_local_date, o.confirmed_transaction_id
            FROM recurring_occurrences o JOIN recurring_rules r ON r.id = o.rule_id
            WHERE o.status = 'pending' AND r.is_enabled = 1
            ORDER BY o.due_local_date, r.name
            """).map { row in
            RecurringOccurrence(id: row["id"], ruleID: row["rule_id"], ruleName: row["name"],
                                dueDate: LocalDate(iso8601: row["due_local_date"])!,
                                confirmedTransactionID: row["confirmed_transaction_id"])
        }
    }

    /// Recover a crash between the successful ledger commit and metadata update.
    /// The immutable operation survives deletion/purge of the confirmed entry.
    private static func reconcileConfirmed(_ db: Database) throws {
        try db.execute(sql: """
            UPDATE recurring_occurrences
            SET status = 'confirmed', confirmed_transaction_id = (SELECT id FROM transactions WHERE id = recurring_occurrences.id)
            WHERE status = 'pending' AND EXISTS (
                SELECT 1 FROM operations WHERE idempotency_key = recurring_occurrences.id
            )
            """)
    }
}
