import AbacusCore
import Foundation

/// Exact CNY display formatting. No floating point ever touches a money value.
public enum MoneyFormat {
    /// `¥1,234.50`, or `-¥30.00` for a negative amount.
    public static func yuan(_ money: Money) -> String {
        "\(sign(money))¥\(groupedMagnitude(money))"
    }

    /// `+¥1,234.50` for positive values, `-¥30.00` for negative ones.
    public static func signedYuan(_ money: Money) -> String {
        if money.isNegative { return "\(yuan(money))" }
        return "+\(yuan(money))"
    }

    /// The ledger sign convention: expense negative, income/refund positive.
    public static func ledger(_ type: TransactionType, amount: Money) -> String {
        switch type {
        case .expense: return "-\(yuan(amount))"
        case .income, .refund: return "+\(yuan(amount))"
        }
    }

    /// `1,234.50` without the currency symbol.
    public static func plain(_ money: Money) -> String {
        "\(sign(money))\(groupedMagnitude(money))"
    }

    // MARK: - Internals

    private static func sign(_ money: Money) -> String {
        money.isNegative ? "-" : ""
    }

    private static func groupedMagnitude(_ money: Money) -> String {
        let magnitude = money.cents.magnitude
        let whole = magnitude / 100
        let fraction = magnitude % 100
        let fractionText = fraction < 10 ? "0\(fraction)" : "\(fraction)"
        return "\(group(String(whole))).\(fractionText)"
    }

    /// Inserts thousands separators into an ASCII digit string.
    static func group(_ digits: String) -> String {
        guard digits.count > 3 else { return digits }
        var reversed = ""
        for (index, character) in digits.reversed().enumerated() {
            if index > 0, index % 3 == 0 {
                reversed.append(",")
            }
            reversed.append(character)
        }
        return String(reversed.reversed())
    }
}
