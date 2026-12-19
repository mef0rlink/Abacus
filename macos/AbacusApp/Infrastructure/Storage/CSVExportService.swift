import AbacusCore
import Foundation

public enum CSVExportService {
    public static func export(database: SQLCipherDatabase, access: LedgerAccessGate, to destination: URL) throws {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        let snapshot = try database.read { try GRDBLedgerStore.snapshot(in: $0) }
        try DurableFile.write(encode(snapshot), to: destination)
    }

    public static func encode(_ snapshot: LedgerSnapshot) -> Data {
        let formatter = ISO8601DateFormatter()
        formatter.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        formatter.formatOptions = [.withInternetDateTime]
        let names = Dictionary(uniqueKeysWithValues: snapshot.budgets.map { ($0.id, $0.name) })
        var rows = ["id,type,date,time with offset,amount,category snapshot,budget names,note,originalExpenseID"]
        for transaction in snapshot.transactions.filter(\.isLive).sorted(by: {
            $0.occurredAt == $1.occurredAt ? $0.id < $1.id : $0.occurredAt < $1.occurredAt
        }) {
            let budgets = snapshot.expenseBudgetLinks.filter { $0.expenseID == transaction.id }
                .sorted { $0.budgetID < $1.budgetID }.compactMap { names[$0.budgetID] }.joined(separator: "; ")
            let cents = transaction.amount.cents
            let amount = "\(cents / 100)." + String(format: "%02lld", cents % 100)
            rows.append([transaction.id, transaction.type.rawValue, transaction.accountingDate.iso8601,
                         formatter.string(from: transaction.occurredAt), amount, transaction.category.displayName,
                         budgets, transaction.note ?? "", transaction.originalExpenseID ?? ""].map(field).joined(separator: ","))
        }
        return Data([0xEF, 0xBB, 0xBF]) + Data((rows.joined(separator: "\r\n") + "\r\n").utf8)
    }

    public static func field(_ value: String) -> String {
        let first = value.drop(while: { $0.isWhitespace || $0.isNewline }).first
        let safe = first.map { "=+-@".contains($0) } == true ? "'" + value : value
        return "\"" + safe.replacingOccurrences(of: "\"", with: "\"\"") + "\""
    }
}
