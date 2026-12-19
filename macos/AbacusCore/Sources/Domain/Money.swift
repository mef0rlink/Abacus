import Foundation

/// A fixed-point monetary amount expressed in the minor currency unit (分, cents).
///
/// Design rules (architecture §4 / requirements §17):
/// * backed by `Int64` cents — binary floating point is never used;
/// * every addition/subtraction/multiplication is overflow-checked and throws
///   ``MoneyError/overflow(_:)`` instead of trapping or wrapping;
/// * `Money` is a value type and `Sendable`.
///
/// P0 scope: only the minimal overflow-safe arithmetic and formatting needed to
/// prove technical feasibility. Full ledger semantics belong to P1.
public struct Money: Sendable, Hashable, Comparable, Codable {
    /// The amount in cents (分).
    public let cents: Int64

    public init(cents: Int64) {
        self.cents = cents
    }

    public static let zero = Money(cents: 0)
    public static let min = Money(cents: Int64.min)
    public static let max = Money(cents: Int64.max)

    public var isZero: Bool { cents == 0 }
    public var isPositive: Bool { cents > 0 }
    public var isNegative: Bool { cents < 0 }

    // MARK: - Comparable

    public static func < (lhs: Money, rhs: Money) -> Bool {
        lhs.cents < rhs.cents
    }

    // MARK: - Overflow-checked arithmetic

    /// Returns `self + other`, throwing on `Int64` overflow.
    public func adding(_ other: Money) throws -> Money {
        let (value, overflow) = cents.addingReportingOverflow(other.cents)
        guard !overflow else { throw MoneyError.overflow(.addition) }
        return Money(cents: value)
    }

    /// Returns `self - other`, throwing on `Int64` overflow.
    public func subtracting(_ other: Money) throws -> Money {
        let (value, overflow) = cents.subtractingReportingOverflow(other.cents)
        guard !overflow else { throw MoneyError.overflow(.subtraction) }
        return Money(cents: value)
    }

    /// Returns `-self`, throwing when `self` is `Int64.min`.
    public func negated() throws -> Money {
        let (value, overflow) = Int64.zero.subtractingReportingOverflow(cents)
        guard !overflow else { throw MoneyError.overflow(.negation) }
        return Money(cents: value)
    }

    /// Returns `self * factor`, throwing on `Int64` overflow.
    ///
    /// Only integer scaling is allowed; there is deliberately no `Double` overload.
    public func multiplied(by factor: Int) throws -> Money {
        let (value, overflow) = cents.multipliedReportingOverflow(by: Int64(factor))
        guard !overflow else { throw MoneyError.overflow(.multiplication) }
        return Money(cents: value)
    }

    // MARK: - Operators (throwing)

    public static func + (lhs: Money, rhs: Money) throws -> Money {
        try lhs.adding(rhs)
    }

    public static func - (lhs: Money, rhs: Money) throws -> Money {
        try lhs.subtracting(rhs)
    }

    public static func * (lhs: Money, rhs: Int) throws -> Money {
        try lhs.multiplied(by: rhs)
    }

    public static prefix func - (value: Money) throws -> Money {
        try value.negated()
    }

    // MARK: - Aggregation

    /// Overflow-checked sum. Throws ``MoneyError/overflow(_:)`` if any step overflows.
    public static func sum<S: Sequence>(_ values: S) throws -> Money where S.Element == Money {
        var total = Money.zero
        for value in values {
            total = try total.adding(value)
        }
        return total
    }

    // MARK: - Input validation (P1)

    /// Parses a plain decimal amount in yuan, e.g. `"38"`, `"38.5"`, `"38.50"`,
    /// `"-1.05"` or `"+0.05"`.
    ///
    /// Rules (architecture §4 / requirements §17):
    /// * at most two fractional digits (分 precision) — more is rejected, never rounded;
    /// * only ASCII digits, one optional leading sign and one decimal point;
    /// * full `Int64` cent range is overflow-checked while scaling, so an
    ///   unrepresentable amount returns `nil` instead of trapping;
    /// * no binary floating point is involved at any step.
    ///
    /// Returns `nil` for empty, malformed or out-of-range input so callers can map
    /// it to a ``MoneyError/invalidAmountText(_:)`` or an input error.
    public init?(decimalString: String) {
        let trimmed = decimalString.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        var body = trimmed
        var isNegative = false
        if body.hasPrefix("-") {
            isNegative = true
            body.removeFirst()
        } else if body.hasPrefix("+") {
            body.removeFirst()
        }
        guard !body.isEmpty else { return nil }

        let parts = body.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count <= 2 else { return nil }

        let wholeText = String(parts[0])
        let fractionText = parts.count == 2 ? String(parts[1]) : ""
        guard !wholeText.isEmpty || !fractionText.isEmpty else { return nil }
        guard fractionText.count <= 2 else { return nil }

        let isASCIIDigits: (Character) -> Bool = { $0.isASCII && $0.isNumber }
        guard wholeText.allSatisfy(isASCIIDigits) else { return nil }
        guard fractionText.allSatisfy(isASCIIDigits) else { return nil }

        // Magnitude is accumulated in UInt64 so that `Int64.min` (magnitude
        // 9223372036854775808) round-trips instead of being rejected.
        let paddedFraction = fractionText.padding(toLength: 2, withPad: "0", startingAt: 0)
        guard let whole = UInt64(wholeText.isEmpty ? "0" : wholeText) else { return nil }
        guard let fraction = UInt64(paddedFraction.isEmpty ? "0" : paddedFraction) else { return nil }

        let (scaled, multiplicationOverflow) = whole.multipliedReportingOverflow(by: 100)
        guard !multiplicationOverflow else { return nil }
        let (magnitude, additionOverflow) = scaled.addingReportingOverflow(fraction)
        guard !additionOverflow else { return nil }

        if isNegative {
            let minMagnitude = UInt64(Int64.max) + 1
            guard magnitude <= minMagnitude else { return nil }
            self.init(cents: magnitude == minMagnitude ? Int64.min : -Int64(magnitude))
        } else {
            guard magnitude <= UInt64(Int64.max) else { return nil }
            self.init(cents: Int64(magnitude))
        }
    }

    /// Returns `self` when strictly positive, otherwise throws
    /// ``MoneyError/notPositive(_:)``. Transaction amounts must pass this check;
    /// balances and posting deltas deliberately do not.
    public func requirePositive() throws -> Money {
        guard isPositive else { throw MoneyError.notPositive(self) }
        return self
    }

    // MARK: - Formatting (no floating point)

    /// A stable decimal representation such as `38.00` or `-1.05`.
    ///
    /// Uses integer division only, so it is safe for any `Int64` including `Int64.min`.
    public var decimalString: String {
        let sign = cents < 0 ? "-" : ""
        let magnitude = cents.magnitude // UInt64, safe for Int64.min
        let yuan = magnitude / 100
        let fraction = magnitude % 100
        let fractionText = fraction < 10 ? "0\(fraction)" : "\(fraction)"
        return "\(sign)\(yuan).\(fractionText)"
    }
}

/// Errors produced by ``Money`` arithmetic.
public enum MoneyError: Error, Equatable, Sendable {
    public enum Operation: String, Sendable, Codable {
        case addition
        case subtraction
        case multiplication
        case negation
    }

    /// The operation would leave the representable `Int64` cent range.
    case overflow(Operation)

    /// The value is not strictly positive where a transaction amount is required.
    case notPositive(Money)

    /// A string could not be parsed as an exact cent amount.
    case invalidAmountText(String)
}

extension MoneyError: CustomStringConvertible {
    public var description: String {
        switch self {
        case .overflow(let operation):
            return "Money.\(operation.rawValue) overflowed Int64 cents"
        case .notPositive(let value):
            return "Money value \(value.decimalString) is not positive"
        case .invalidAmountText(let text):
            return "Money input \"\(text)\" is not a valid exact cent amount"
        }
    }
}
