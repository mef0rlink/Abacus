package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1MoneyTest {
    @Test
    fun arithmeticHappyPath() {
        val a = Money(3_800L)
        val b = Money(1_200L)

        assertEquals(Money(5_000L), a + b)
        assertEquals(Money(2_600L), a - b)
        assertEquals(Money(11_400L), a * 3)
        assertEquals(Money(11_400L), a * 3L)
        assertEquals(Money(-3_800L), -a)
        assertEquals(Money(6_200L), Money.sum(listOf(a, b, b)))
    }

    @Test
    fun additionOverflowThrows() {
        val ex1 = assertThrows(MoneyException.Overflow::class.java) {
            Money.MAX + Money(1L)
        }
        assertEquals(MoneyOverflowOperation.ADDITION, ex1.operation)

        val ex2 = assertThrows(MoneyException.Overflow::class.java) {
            Money.sum(listOf(Money.MAX, Money(1L)))
        }
        assertEquals(MoneyOverflowOperation.ADDITION, ex2.operation)
    }

    @Test
    fun subtractionAndNegationOverflowThrow() {
        val subEx = assertThrows(MoneyException.Overflow::class.java) {
            Money.MIN - Money(1L)
        }
        assertEquals(MoneyOverflowOperation.SUBTRACTION, subEx.operation)

        val negEx = assertThrows(MoneyException.Overflow::class.java) {
            -Money.MIN
        }
        assertEquals(MoneyOverflowOperation.NEGATION, negEx.operation)
    }

    @Test
    fun multiplicationOverflowThrows() {
        val mul1 = assertThrows(MoneyException.Overflow::class.java) {
            Money.MAX * 2
        }
        assertEquals(MoneyOverflowOperation.MULTIPLICATION, mul1.operation)

        val mul2 = assertThrows(MoneyException.Overflow::class.java) {
            Money.MIN * -1L
        }
        assertEquals(MoneyOverflowOperation.MULTIPLICATION, mul2.operation)
    }

    @Test
    fun parsesPlainAmounts() {
        assertEquals(Money(3_800L), Money.parseDecimalOrNull("38"))
        assertEquals(Money(3_850L), Money.parseDecimalOrNull("38.5"))
        assertEquals(Money(3_850L), Money.parseDecimalOrNull("38.50"))
        assertEquals(Money(5L), Money.parseDecimalOrNull("0.05"))
        assertEquals(Money(-105L), Money.parseDecimalOrNull("-1.05"))
        assertEquals(Money(5L), Money.parseDecimalOrNull("+0.05"))
        assertEquals(Money(1_234L), Money.parseDecimalOrNull(" 12.34 "))
        assertEquals(Money(50L), Money.parseDecimalOrNull(".5"))
        assertEquals(Money(500L), Money.parseDecimalOrNull("5."))
        assertEquals(Money(3_850L), Money.parseDecimal("38.50"))
    }

    @Test
    fun rejectsImpreciseAndMalformedInput() {
        assertNull(Money.parseDecimalOrNull("1.234"))
        assertNull(Money.parseDecimalOrNull("1.2.3"))
        assertNull(Money.parseDecimalOrNull("abc"))
        assertNull(Money.parseDecimalOrNull("1a"))
        assertNull(Money.parseDecimalOrNull("1,000"))
        assertNull(Money.parseDecimalOrNull(""))
        assertNull(Money.parseDecimalOrNull("   "))
        assertNull(Money.parseDecimalOrNull("."))
        assertNull(Money.parseDecimalOrNull("-"))
        assertNull(Money.parseDecimalOrNull("+"))
        assertNull(Money.parseDecimalOrNull("1.23.45"))

        val ex = assertThrows(MoneyException.InvalidAmountText::class.java) {
            Money.parseDecimal("1.234")
        }
        assertEquals("1.234", ex.text)
    }

    @Test
    fun rejectsParseOverflowWithoutTrapping() {
        assertNull(Money.parseDecimalOrNull("92233720368547759"))
        assertNull(Money.parseDecimalOrNull("-92233720368547759"))
        assertNull(Money.parseDecimalOrNull("92233720368547758.08"))
        assertNull(Money.parseDecimalOrNull("-92233720368547758.09"))
        assertNull(Money.parseDecimalOrNull("184467440737095516.99"))
    }

    @Test
    fun decimalStringAndRoundTripFullLongRange() {
        assertEquals("38.00", Money(3_800L).decimalString)
        assertEquals("-1.05", Money(-105L).decimalString)
        assertEquals("0.05", Money(5L).decimalString)
        assertEquals("0.00", Money.ZERO.decimalString)
        assertEquals("-0.01", Money(-1L).decimalString)
        assertEquals("-92233720368547758.08", Money.MIN.decimalString)
        assertEquals("92233720368547758.07", Money.MAX.decimalString)

        assertEquals(Money.MAX, Money.parseDecimalOrNull(Money.MAX.decimalString))
        assertEquals(Money.MIN, Money.parseDecimalOrNull(Money.MIN.decimalString))
    }

    @Test
    fun requirePositiveAndPredicates() {
        assertTrue(Money(1L).isPositive)
        assertFalse(Money.ZERO.isPositive)
        assertTrue(Money.ZERO.isZero)
        assertTrue(Money(-1L).isNegative)

        assertEquals(Money(1L), Money(1L).requirePositive())
        val zeroEx = assertThrows(MoneyException.NotPositive::class.java) {
            Money.ZERO.requirePositive()
        }
        assertEquals(Money.ZERO, zeroEx.value)

        val negEx = assertThrows(MoneyException.NotPositive::class.java) {
            Money(-1L).requirePositive()
        }
        assertEquals(Money(-1L), negEx.value)
    }

    @Test
    fun moneyExceptionDescriptionsAreStableAndFloatFree() {
        assertTrue(MoneyException.Overflow(MoneyOverflowOperation.ADDITION).message!!.contains("overflowed"))
        assertTrue(MoneyException.NotPositive(Money(-1L)).message!!.contains("-0.01"))
        assertTrue(MoneyException.InvalidAmountText("abc").message!!.contains("abc"))
    }
}
