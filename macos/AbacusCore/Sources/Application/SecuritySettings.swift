import Foundation

public enum AutoLockInterval: Int, Codable, Sendable, CaseIterable, Identifiable {
    case immediately = 0
    case oneMinute = 1
    case fiveMinutes = 5
    case fifteenMinutes = 15
    case thirtyMinutes = 30
    case never = -1

    public var id: Int { rawValue }
    public var seconds: TimeInterval? { self == .never ? nil : TimeInterval(rawValue * 60) }
    public var title: String {
        switch self {
        case .immediately: "立即"
        case .never: "永不"
        default: "\(rawValue) 分钟"
        }
    }
}

public enum BackupFrequency: String, Codable, Sendable, CaseIterable, Identifiable {
    case daily, weekly
    public var id: String { rawValue }
    public var title: String { self == .daily ? "每天" : "每周" }
}

public enum HotkeyChoice: String, Codable, Sendable, CaseIterable, Identifiable {
    case optionCommandK, controlOptionCommandK
    public var id: String { rawValue }
    public var title: String { self == .optionCommandK ? "⌥⌘K" : "⌃⌥⌘K" }
}

public struct SecuritySettings: Codable, Equatable, Sendable {
    public var requireAuthenticationAtLaunch = true
    public var autoLock: AutoLockInterval = .fiveMinutes
    public var automaticBackup = false
    public var backupFrequency: BackupFrequency = .daily
    public var backupHour = 22
    public var backupMinute = 0
    public var lastBackupAt: Date?
    public var automaticBackupEnabledAt: Date?
    public var appearanceTheme = "systemNative"
    public var needsPresetCategories = false
    public var onboardingReminderEnabled = false
    public var onboardingReminderHour = 21
    public var dailyReminderEnabled = false
    public var emptyDayReminderEnabled = false
    public var reminderHour = 21
    public var reminderMinute = 0
    public var launchAtLogin = false
    public var hotkeyChoice: HotkeyChoice = .optionCommandK
    public var pendingFirstBudget: FirstBudgetSetup?

    public init() {}

    private enum CodingKeys: String, CodingKey {
        case requireAuthenticationAtLaunch, autoLock, automaticBackup, backupFrequency, backupHour, backupMinute
        case lastBackupAt, automaticBackupEnabledAt, appearanceTheme, needsPresetCategories, onboardingReminderEnabled, onboardingReminderHour, pendingFirstBudget
        case dailyReminderEnabled, emptyDayReminderEnabled, reminderHour, reminderMinute, launchAtLogin, hotkeyChoice
    }

    public init(from decoder: Decoder) throws {
        self.init()
        let values = try decoder.container(keyedBy: CodingKeys.self)
        requireAuthenticationAtLaunch = try values.decodeIfPresent(Bool.self, forKey: .requireAuthenticationAtLaunch) ?? true
        autoLock = try values.decodeIfPresent(AutoLockInterval.self, forKey: .autoLock) ?? .fiveMinutes
        automaticBackup = try values.decodeIfPresent(Bool.self, forKey: .automaticBackup) ?? false
        backupFrequency = try values.decodeIfPresent(BackupFrequency.self, forKey: .backupFrequency) ?? .daily
        backupHour = try values.decodeIfPresent(Int.self, forKey: .backupHour) ?? 22
        backupMinute = try values.decodeIfPresent(Int.self, forKey: .backupMinute) ?? 0
        lastBackupAt = try values.decodeIfPresent(Date.self, forKey: .lastBackupAt)
        automaticBackupEnabledAt = try values.decodeIfPresent(Date.self, forKey: .automaticBackupEnabledAt)
        appearanceTheme = try values.decodeIfPresent(String.self, forKey: .appearanceTheme) ?? "systemNative"
        needsPresetCategories = try values.decodeIfPresent(Bool.self, forKey: .needsPresetCategories) ?? false
        onboardingReminderEnabled = try values.decodeIfPresent(Bool.self, forKey: .onboardingReminderEnabled) ?? false
        onboardingReminderHour = try values.decodeIfPresent(Int.self, forKey: .onboardingReminderHour) ?? 21
        dailyReminderEnabled = try values.decodeIfPresent(Bool.self, forKey: .dailyReminderEnabled) ?? onboardingReminderEnabled
        emptyDayReminderEnabled = try values.decodeIfPresent(Bool.self, forKey: .emptyDayReminderEnabled) ?? false
        reminderHour = try values.decodeIfPresent(Int.self, forKey: .reminderHour) ?? onboardingReminderHour
        reminderMinute = try values.decodeIfPresent(Int.self, forKey: .reminderMinute) ?? 0
        launchAtLogin = try values.decodeIfPresent(Bool.self, forKey: .launchAtLogin) ?? false
        hotkeyChoice = try values.decodeIfPresent(HotkeyChoice.self, forKey: .hotkeyChoice) ?? .optionCommandK
        pendingFirstBudget = try values.decodeIfPresent(FirstBudgetSetup.self, forKey: .pendingFirstBudget)
    }

    public func backupIsDue(at now: Date) -> Bool {
        guard automaticBackup else { return false }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        calendar.firstWeekday = 2
        let start = calendar.startOfDay(for: now)
        guard let scheduled = calendar.date(byAdding: .minute, value: backupHour * 60 + backupMinute, to: start) else { return false }
        let dueDay = now >= scheduled ? start : calendar.date(byAdding: .day, value: -1, to: start)!
        guard let lastBackupAt else {
            guard let enabled = automaticBackupEnabledAt else { return now >= scheduled }
            let mostRecentDue = calendar.date(byAdding: .minute, value: backupHour * 60 + backupMinute, to: dueDay)!
            return mostRecentDue >= enabled
        }
        if backupFrequency == .daily { return lastBackupAt < dueDay }
        guard let week = calendar.dateInterval(of: .weekOfYear, for: dueDay) else { return false }
        return lastBackupAt < week.start
    }
}

public struct FirstBudgetSetup: Codable, Equatable, Sendable {
    public let name: String
    public let amount: Money
    public let start: LocalDate
    public let end: LocalDate

    public init(name: String, amount: Money, start: LocalDate, end: LocalDate) {
        self.name = name; self.amount = amount; self.start = start; self.end = end
    }
}

public struct BackupSummary: Codable, Equatable, Sendable {
    public let createdAt: Date
    public let schemaVersion: Int
    public let transactionCount: Int
    public let budgetCount: Int
    public let categoryCount: Int
    public let revision: Int64

    public init(createdAt: Date, schemaVersion: Int, transactionCount: Int, budgetCount: Int,
                categoryCount: Int, revision: Int64) {
        self.createdAt = createdAt
        self.schemaVersion = schemaVersion
        self.transactionCount = transactionCount
        self.budgetCount = budgetCount
        self.categoryCount = categoryCount
        self.revision = revision
    }
}
