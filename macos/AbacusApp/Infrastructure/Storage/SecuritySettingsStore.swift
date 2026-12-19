import AbacusCore
import Foundation
import GRDB

public enum SecuritySettingsStore {
    private static let key = "p6.security"

    public static func load(_ database: SQLCipherDatabase) throws -> SecuritySettings {
        try database.read { db in
            guard let value = try String.fetchOne(db, sql: "SELECT value FROM settings WHERE key = ?", arguments: [key]),
                  let data = value.data(using: .utf8) else { return SecuritySettings() }
            let settings = try JSONDecoder().decode(SecuritySettings.self, from: data)
            guard (0..<24).contains(settings.backupHour), (0..<60).contains(settings.backupMinute),
                  (0..<24).contains(settings.onboardingReminderHour),
                  (0..<24).contains(settings.reminderHour), (0..<60).contains(settings.reminderMinute) else {
                throw SecurityServiceError.validationFailed
            }
            return settings
        }
    }

    public static func save(_ settings: SecuritySettings, database: SQLCipherDatabase,
                            access: LedgerAccessGate, now: Date) throws {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        try saveAuthorized(settings, database: database, now: now)
    }

    static func saveAuthorized(_ settings: SecuritySettings, database: SQLCipherDatabase, now: Date) throws {
        guard (0..<24).contains(settings.backupHour), (0..<60).contains(settings.backupMinute),
              (0..<24).contains(settings.onboardingReminderHour),
              (0..<24).contains(settings.reminderHour), (0..<60).contains(settings.reminderMinute) else {
            throw SecurityServiceError.validationFailed
        }
        let value = String(decoding: try JSONEncoder().encode(settings), as: UTF8.self)
        try database.write { db in
            try db.execute(sql: "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                           arguments: [key, value, now.timeIntervalSince1970])
        }
    }
}
