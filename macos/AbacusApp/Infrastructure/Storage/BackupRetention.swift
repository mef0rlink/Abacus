import Foundation

public enum BackupRetention {
    public static func fileName(at date: Date, safety: Bool = false) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
        return (safety ? "abacus-safety-" : "abacus-auto-") + formatter.string(from: date)
            + "-" + UUID().uuidString + ".abacusbackup"
    }

    public static func prune(directory: URL) throws {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.isRegularFileKey])
        let candidates: [(url: URL, date: Date)] = files.compactMap { url in
            let name = url.lastPathComponent
            guard name.hasPrefix("abacus-auto-"), name.hasSuffix(".abacusbackup"), name.count == 78,
                  (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else { return nil }
            let start = name.index(name.startIndex, offsetBy: 12)
            let end = name.index(start, offsetBy: 16)
            let uuidStart = name.index(after: end)
            let uuidEnd = name.index(uuidStart, offsetBy: 36)
            guard name[end] == "-", UUID(uuidString: String(name[uuidStart..<uuidEnd])) != nil,
                  let date = formatter.date(from: String(name[start..<end])) else { return nil }
            return (url, date)
        }.sorted { $0.date > $1.date }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        calendar.firstWeekday = 2
        var days = Set<Date>()
        var weeks = Set<Date>()
        var keep = Set<URL>()
        for candidate in candidates {
            let day = calendar.startOfDay(for: candidate.date)
            if days.count < 7, days.insert(day).inserted { keep.insert(candidate.url) }
            if let week = calendar.dateInterval(of: .weekOfYear, for: candidate.date)?.start,
               weeks.count < 4, weeks.insert(week).inserted { keep.insert(candidate.url) }
        }
        for candidate in candidates where !keep.contains(candidate.url) { try FileManager.default.removeItem(at: candidate.url) }
    }
}
