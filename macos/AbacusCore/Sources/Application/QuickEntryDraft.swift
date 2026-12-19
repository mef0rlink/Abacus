import Foundation

/// The three entry kinds of the quick-entry form.
public enum QuickEntryKind: String, Sendable, Hashable, Codable, CaseIterable, Identifiable {
    case expense
    case income
    case refund

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .expense: return "支出"
        case .income: return "收入"
        case .refund: return "退款"
        }
    }
}

/// One target pool of an income split (requirements §5.3, scenario F).
public enum IncomeSplitKind: String, Sendable, Hashable, Codable, CaseIterable, Identifiable {
    case budget
    case savings
    case unallocated

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .budget: return "预算"
        case .savings: return "储蓄"
        case .unallocated: return "未分配"
        }
    }
}

/// A single income split slice holding raw text; the exact cent amount is parsed
/// only when the command is built, so no `Double` ever touches a money value.
public struct IncomeSplitDraft: Sendable, Equatable, Identifiable {
    public let id: String
    public var kind: IncomeSplitKind
    /// Set iff `kind == .budget`.
    public var budgetID: String?
    public var amountText: String

    public init(
        id: String = UUID().uuidString,
        kind: IncomeSplitKind,
        budgetID: String? = nil,
        amountText: String = ""
    ) {
        self.id = id
        self.kind = kind
        self.budgetID = budgetID
        self.amountText = amountText
    }

    /// The exact parsed cents, or `nil` when the text is malformed.
    public var parsedAmount: Money? { Money(decimalString: amountText) }

    /// The concrete pool for this slice.
    public func resolvedPoolID() throws -> String {
        switch kind {
        case .budget:
            guard let budgetID, !budgetID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw DraftValidationError.incomeSplitMissingBudget
            }
            return LedgerPoolIDs.budgetPool(budgetID)
        case .savings:
            return LedgerPoolIDs.savings
        case .unallocated:
            return LedgerPoolIDs.unallocated
        }
    }
}

/// The quick-entry draft (requirements §4.4/§5): a pure value the form edits.
///
/// It owns amount parsing, income-split summation and refund-original validation,
/// and compiles itself into a ``LedgerCommand`` for the prepare → commit pipeline.
/// Nothing here writes, and no balance is derived locally.
public struct QuickEntryDraft: Sendable, Equatable {
    public var kind: QuickEntryKind
    public var amountText: String
    public var occurredAt: Date
    public var categoryID: String?
    /// Display name captured by the form; the planner re-resolves it from the
    /// current category definition and never trusts this stale name.
    public var categoryName: String?
    public var budgetIDs: [String]
    public var note: String
    public var incomeSplits: [IncomeSplitDraft]
    public var originalExpenseID: String?

    public init(
        kind: QuickEntryKind = .expense,
        amountText: String = "",
        occurredAt: Date = Date(),
        categoryID: String? = nil,
        categoryName: String? = nil,
        budgetIDs: [String] = [],
        note: String = "",
        incomeSplits: [IncomeSplitDraft] = [],
        originalExpenseID: String? = nil
    ) {
        self.kind = kind
        self.amountText = amountText
        self.occurredAt = occurredAt
        self.categoryID = categoryID
        self.categoryName = categoryName
        self.budgetIDs = budgetIDs
        self.note = note
        self.incomeSplits = incomeSplits
        self.originalExpenseID = originalExpenseID
    }

    // MARK: - Validation / compilation

    /// `true` when ``buildCommand(id:recordedAt:)`` would succeed.
    public var isSavable: Bool {
        (try? buildCommand(id: "validation-probe", recordedAt: occurredAt)) != nil
    }

    /// The exact parsed income amount, or `nil` when the amount text is invalid.
    public var parsedAmount: Money? { Money(decimalString: amountText) }

    /// Parsed total of every income split, or `nil` when any slice is malformed.
    public var parsedSplitTotal: Money? {
        var total = Money.zero
        for split in incomeSplits {
            guard let amount = split.parsedAmount, amount.isPositive else { return nil }
            guard let next = try? total.adding(amount) else { return nil }
            total = next
        }
        return total
    }

    /// Compiles the draft into a domain command, rejecting any invalid input.
    public func buildCommand(id: String, recordedAt: Date, settlementRecoverySelections: [SettlementRecoverySelection] = []) throws -> LedgerCommand {
        let amount = try parseAmount()
        let category = categorySnapshot
        let trimmedNote = note.trimmingCharacters(in: .whitespacesAndNewlines)

        switch kind {
        case .expense:
            return .recordExpense(
                ExpenseCommand(
                    id: id,
                    amount: amount,
                    occurredAt: occurredAt,
                    recordedAt: recordedAt,
                    category: category,
                    budgetIDs: budgetIDs,
                    note: trimmedNote.isEmpty ? nil : trimmedNote,
                    settlementRecoverySelections: settlementRecoverySelections
                )
            )
        case .income:
            guard !incomeSplits.isEmpty else { throw DraftValidationError.incomeSplitEmpty }
            var allocations: [IncomeAllocationTarget] = []
            var total = Money.zero
            for split in incomeSplits {
                guard let splitAmount = split.parsedAmount, splitAmount.isPositive else {
                    throw DraftValidationError.incomeSplitInvalidAmount(split.amountText)
                }
                allocations.append(
                    IncomeAllocationTarget(poolID: try split.resolvedPoolID(), amount: splitAmount)
                )
                total = try total.adding(splitAmount)
            }
            guard total == amount else {
                throw DraftValidationError.incomeSplitSumMismatch(total: amount, splits: total)
            }
            return .recordIncome(
                IncomeCommand(
                    id: id,
                    amount: amount,
                    occurredAt: occurredAt,
                    recordedAt: recordedAt,
                    category: category,
                    allocations: allocations,
                    note: trimmedNote.isEmpty ? nil : trimmedNote
                )
            )
        case .refund:
            guard let originalExpenseID,
                  !originalExpenseID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else {
                throw DraftValidationError.missingOriginalExpense
            }
            return .recordRefund(
                RefundCommand(
                    id: id,
                    amount: amount,
                    occurredAt: occurredAt,
                    recordedAt: recordedAt,
                    originalExpenseID: originalExpenseID,
                    category: category,
                    note: trimmedNote.isEmpty ? nil : trimmedNote
                )
            )
        }
    }

    /// Resets every user-entered value, used when the ledger locks.
    public mutating func clear() {
        self = QuickEntryDraft(kind: kind, occurredAt: occurredAt)
    }

    // MARK: - Internals

    private func parseAmount() throws -> Money {
        guard let money = Money(decimalString: amountText) else {
            throw DraftValidationError.invalidAmount(amountText)
        }
        guard money.isPositive else {
            throw DraftValidationError.amountNotPositive
        }
        return money
    }

    private var categorySnapshot: CategorySnapshot {
        guard let categoryID else { return .uncategorized }
        return CategorySnapshot(categoryID: categoryID, name: categoryName)
    }
}

/// A rejected quick-entry draft. Every case carries a zh-Hans message and is
/// `Equatable` so tests and the UI can assert on it.
public enum DraftValidationError: Error, Equatable, Sendable {
    case invalidAmount(String)
    case amountNotPositive
    case incomeSplitEmpty
    case incomeSplitMissingBudget
    case incomeSplitInvalidAmount(String)
    case incomeSplitSumMismatch(total: Money, splits: Money)
    case missingOriginalExpense

    public var message: String {
        switch self {
        case .invalidAmount:
            return "金额格式不正确，最多两位小数"
        case .amountNotPositive:
            return "金额必须大于 0"
        case .incomeSplitEmpty:
            return "请为收入至少添加一项分配"
        case .incomeSplitMissingBudget:
            return "分配到预算时请选择一个具体预算"
        case .incomeSplitInvalidAmount:
            return "分配金额格式不正确"
        case .incomeSplitSumMismatch(let total, let splits):
            return "各分配之和 ¥\(splits.decimalString) 必须等于收入总额 ¥\(total.decimalString)"
        case .missingOriginalExpense:
            return "退款必须选择一笔原支出"
        }
    }
}
