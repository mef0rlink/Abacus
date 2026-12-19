import Foundation
import Testing

@testable import AbacusCore

@Suite("P1 Money 定点解析与边界")
struct P1MoneyTests {
    @Test("普通十进制字符串按分精确解析")
    func parsesPlainAmounts() {
        #expect(Money(decimalString: "38") == Money(cents: 3_800))
        #expect(Money(decimalString: "38.5") == Money(cents: 3_850))
        #expect(Money(decimalString: "38.50") == Money(cents: 3_850))
        #expect(Money(decimalString: "0.05") == Money(cents: 5))
        #expect(Money(decimalString: "-1.05") == Money(cents: -105))
        #expect(Money(decimalString: "+0.05") == Money(cents: 5))
        #expect(Money(decimalString: " 12.34 ") == Money(cents: 1_234))
        #expect(Money(decimalString: ".5") == Money(cents: 50))
        #expect(Money(decimalString: "5.") == Money(cents: 500))
    }

    @Test("超过两位小数、字母或多点一律拒绝而非四舍五入")
    func rejectsImpreciseInput() {
        #expect(Money(decimalString: "1.234") == nil)
        #expect(Money(decimalString: "1.2.3") == nil)
        #expect(Money(decimalString: "abc") == nil)
        #expect(Money(decimalString: "1a") == nil)
        #expect(Money(decimalString: "1,000") == nil)
        #expect(Money(decimalString: "") == nil)
        #expect(Money(decimalString: "   ") == nil)
        #expect(Money(decimalString: ".") == nil)
        #expect(Money(decimalString: "-") == nil)
        #expect(Money(decimalString: "1.23.45") == nil)
    }

    @Test("解析溢出返回 nil，不 trap")
    func rejectsOverflow() {
        #expect(Money(decimalString: "92233720368547759") == nil)
        #expect(Money(decimalString: "-92233720368547759") == nil)
    }

    @Test("Int64.min 与 Int64.max 都能精确往返")
    func roundTripsFullRange() {
        #expect(Money(decimalString: Money.max.decimalString) == Money.max)
        #expect(Money(decimalString: Money.min.decimalString) == Money.min)
        #expect(Money.min.decimalString == "-92233720368547758.08")
    }

    @Test("requirePositive 对 0 与负数抛出 notPositive")
    func requirePositive() throws {
        #expect(try Money(cents: 1).requirePositive() == Money(cents: 1))
        #expect(throws: MoneyError.notPositive(Money.zero)) {
            _ = try Money.zero.requirePositive()
        }
        #expect(throws: MoneyError.notPositive(Money(cents: -1))) {
            _ = try Money(cents: -1).requirePositive()
        }
    }

    @Test("MoneyError 描述稳定且不含浮点")
    func errorDescriptions() {
        #expect(MoneyError.overflow(.addition).description.contains("overflowed"))
        #expect(MoneyError.notPositive(Money(cents: -1)).description.contains("-0.01"))
        #expect(MoneyError.invalidAmountText("abc").description.contains("abc"))
    }
}
