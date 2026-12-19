import Foundation

/// The statistical fact kinds (architecture §5, requirements §5).
///
/// A refund is deliberately its own kind rather than a negative income or a
/// negative expense: statistics attribute it to the original expense date while
/// the ledger still shows an arrival record on its own date (requirements §6.2).
public enum TransactionType: String, Sendable, Hashable, Codable, CaseIterable {
    case expense
    case income
    case refund
}

/// The category name frozen onto a transaction when it is created or re-assigned
/// (architecture §6).
///
/// Renaming a category definition must never rewrite history, so the snapshot is
/// stored on the transaction, not on `categories`.
public struct CategorySnapshot: Sendable, Hashable, Codable {
    /// Stable category identifier; `nil` for "未分类".
    public let categoryID: String?
    /// The name captured at creation time; `nil` means "未分类".
    public let name: String?

    public static let uncategorizedName = "未分类"

    public init(categoryID: String?, name: String?) {
        self.categoryID = categoryID
        self.name = name
    }

    public static let uncategorized = CategorySnapshot(categoryID: nil, name: nil)

    /// The display name, falling back to "未分类".
    public var displayName: String { name ?? Self.uncategorizedName }
}

/// A statistical fact: expense, income or refund.
///
/// Invariants owned by this type:
/// * `amount` is strictly positive — direction is expressed by `type` and by the
///   sign of postings, never by a negative amount;
/// * a refund must reference an original expense (`originalExpenseID != nil`);
/// * an expense/income must not reference one.
public struct Transaction: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let type: TransactionType
    /// Strictly positive cents.
    public let amount: Money
    public let occurredAt: Date
    /// Fixed Asia/Shanghai local date used for statistics attribution.
    public let accountingDate: LocalDate
    /// When this row was written.
    public let recordedAt: Date
    public let category: CategorySnapshot
    /// Only non-`nil` for ``TransactionType/refund``.
    public let originalExpenseID: String?
    public let note: String?
    public let revision: Int64
    public let deletedAt: Date?

    public init(
        id: String,
        type: TransactionType,
        amount: Money,
        occurredAt: Date,
        recordedAt: Date,
        category: CategorySnapshot = .uncategorized,
        originalExpenseID: String? = nil,
        note: String? = nil,
        revision: Int64 = 1,
        deletedAt: Date? = nil
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "transaction.id") }
        guard amount.isPositive else {
            throw LedgerInputViolation.amountNotPositive(field: "transaction.amount", value: amount)
        }
        switch type {
        case .refund:
            guard let originalExpenseID, !originalExpenseID.isEmpty else {
                throw LedgerInputViolation.refundRequiresOriginalExpense
            }
        case .expense, .income:
            guard originalExpenseID == nil else {
                throw LedgerInputViolation.nonRefundHasOriginalExpense(type: type)
            }
        }
        self.id = id
        self.type = type
        self.amount = amount
        self.occurredAt = occurredAt
        self.accountingDate = try LocalDate(date: occurredAt)
        self.recordedAt = recordedAt
        self.category = category
        self.originalExpenseID = originalExpenseID
        self.note = note
        self.revision = revision
        self.deletedAt = deletedAt
    }

    /// Whether this row participates in statistics (soft-deleted rows do not).
    public var isLive: Bool { deletedAt == nil }
}
