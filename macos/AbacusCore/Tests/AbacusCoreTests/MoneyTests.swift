import Foundation
import Testing

@testable import AbacusCore

@Suite("P0 Money 溢出安全")
struct MoneyTests {
    @Test("加减乘取负的正常路径")
    func arithmeticHappyPath() throws {
        let a = Money(cents: 3_800)
        let b = Money(cents: 1_200)

        #expect(try a + b == Money(cents: 5_000))
        #expect(try a - b == Money(cents: 2_600))
        #expect(try a * 3 == Money(cents: 11_400))
        #expect(try -a == Money(cents: -3_800))
        #expect(try Money.sum([a, b, b]) == Money(cents: 6_200))
    }

    @Test("Int64.max 加法溢出抛错且不静默回绕")
    func additionOverflow() {
        #expect(throws: MoneyError.overflow(.addition)) {
            _ = try Money.max + Money(cents: 1)
        }
        #expect(throws: MoneyError.overflow(.addition)) {
            _ = try Money.sum([Money.max, Money(cents: 1)])
        }
    }

    @Test("Int64.min 减法与取负溢出抛错")
    func subtractionAndNegationOverflow() {
        #expect(throws: MoneyError.overflow(.subtraction)) {
            _ = try Money.min - Money(cents: 1)
        }
        #expect(throws: MoneyError.overflow(.negation)) {
            _ = try -Money.min
        }
    }

    @Test("乘法溢出抛错")
    func multiplicationOverflow() {
        #expect(throws: MoneyError.overflow(.multiplication)) {
            _ = try Money.max * 2
        }
        #expect(throws: MoneyError.overflow(.multiplication)) {
            _ = try Money.min * -1
        }
    }

    @Test("整数定点格式化覆盖 Int64.min，且不使用浮点")
    func decimalStringBoundaries() {
        #expect(Money(cents: 3_800).decimalString == "38.00")
        #expect(Money(cents: -105).decimalString == "-1.05")
        #expect(Money(cents: 5).decimalString == "0.05")
        #expect(Money(cents: Int64.min).decimalString == "-92233720368547758.08")
    }
}
