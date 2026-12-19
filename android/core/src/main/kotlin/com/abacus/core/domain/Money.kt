package com.abacus.core.domain

import kotlinx.serialization.Serializable

/**
 * Overflow operation discriminator for [MoneyException.Overflow].
 */
enum class MoneyOverflowOperation {
    ADDITION,
    SUBTRACTION,
    MULTIPLICATION,
    NEGATION,
}

/**
 * Typed failures thrown by [Money] arithmetic, parsing, and positivity checks.
 */
sealed class MoneyException(message: String) : RuntimeException(message) {
    data class Overflow(val operation: MoneyOverflowOperation) :
        MoneyException("Money.${operation.name.lowercase()} overflowed Long cents")

    data class NotPositive(val value: Money) :
        MoneyException("Money value ${value.decimalString} is not positive")

    data class InvalidAmountText(val text: String) :
        MoneyException("Money input \"$text\" is not a valid exact cent amount")
}

/**
 * Fixed-point monetary amount expressed in minor currency units (分, cents).
 *
 * Backed strictly by signed 64-bit integer [cents] without any floating-point
 * representation or arithmetic. Every arithmetic operation checks for overflow.
 */
@Serializable
data class Money(val cents: Long) : Comparable<Money> {
    val isZero: Boolean get() = cents == 0L
    val isPositive: Boolean get() = cents > 0L
    val isNegative: Boolean get() = cents < 0L

    override fun compareTo(other: Money): Int = cents.compareTo(other.cents)

    fun plusExact(other: Money): Money =
        try {
            Money(Math.addExact(cents, other.cents))
        } catch (_: ArithmeticException) {
            throw MoneyException.Overflow(MoneyOverflowOperation.ADDITION)
        }

    operator fun plus(other: Money): Money = plusExact(other)

    fun minusExact(other: Money): Money =
        try {
            Money(Math.subtractExact(cents, other.cents))
        } catch (_: ArithmeticException) {
            throw MoneyException.Overflow(MoneyOverflowOperation.SUBTRACTION)
        }

    operator fun minus(other: Money): Money = minusExact(other)

    fun negatedExact(): Money =
        try {
            Money(Math.negateExact(cents))
        } catch (_: ArithmeticException) {
            throw MoneyException.Overflow(MoneyOverflowOperation.NEGATION)
        }

    operator fun unaryMinus(): Money = negatedExact()

    fun timesExact(factor: Long): Money =
        try {
            Money(Math.multiplyExact(cents, factor))
        } catch (_: ArithmeticException) {
            throw MoneyException.Overflow(MoneyOverflowOperation.MULTIPLICATION)
        }

    fun timesExact(factor: Int): Money = timesExact(factor.toLong())

    operator fun times(factor: Long): Money = timesExact(factor)

    operator fun times(factor: Int): Money = timesExact(factor)

    /**
     * Ensures this value is strictly positive (`> 0`), throwing [MoneyException.NotPositive] otherwise.
     */
    fun requirePositive(): Money {
        if (!isPositive) {
            throw MoneyException.NotPositive(this)
        }
        return this
    }

    /**
     * Exact decimal representation in yuan (e.g. `"38.00"` or `"-1.05"`).
     * Safe for every `Long` including [Long.MIN_VALUE].
     */
    val decimalString: String
        get() {
            val sign = if (cents < 0L) "-" else ""
            // Convert magnitude in ULong so Long.MIN_VALUE never overflows negation.
            val magnitude: ULong =
                if (cents < 0L) (-(cents + 1L)).toULong() + 1uL else cents.toULong()
            val yuan = magnitude / 100uL
            val fraction = magnitude % 100uL
            val fractionText = if (fraction < 10uL) "0$fraction" else "$fraction"
            return "$sign$yuan.$fractionText"
        }

    companion object {
        val ZERO = Money(0L)
        val MIN = Money(Long.MIN_VALUE)
        val MAX = Money(Long.MAX_VALUE)

        private val MAX_DIV_100 = ULong.MAX_VALUE / 100uL
        private val MIN_MAGNITUDE = Long.MAX_VALUE.toULong() + 1uL

        fun sum(values: Iterable<Money>): Money {
            var total = ZERO
            for (value in values) {
                total = total.plusExact(value)
            }
            return total
        }

        /**
         * Parses a plain decimal string in yuan (up to 2 fractional digits).
         * Rejects malformed strings, >2 decimal digits, and out-of-range values.
         */
        fun parseDecimalOrNull(text: String): Money? {
            val trimmed = text.trim { it.isWhitespace() }
            if (trimmed.isEmpty()) return null

            var isNegative = false
            val body = when {
                trimmed.startsWith("-") -> {
                    isNegative = true
                    trimmed.substring(1)
                }
                trimmed.startsWith("+") -> trimmed.substring(1)
                else -> trimmed
            }
            if (body.isEmpty()) return null

            val parts = body.split('.')
            if (parts.size > 2) return null

            val wholeText = parts[0]
            val fractionText = if (parts.size == 2) parts[1] else ""
            if (wholeText.isEmpty() && fractionText.isEmpty()) return null
            if (fractionText.length > 2) return null
            if (!wholeText.all { it in '0'..'9' }) return null
            if (!fractionText.all { it in '0'..'9' }) return null

            val paddedFraction = fractionText.padEnd(2, '0')
            val whole = (if (wholeText.isEmpty()) "0" else wholeText).toULongOrNull() ?: return null
            val fraction = paddedFraction.toULongOrNull() ?: return null

            if (whole > MAX_DIV_100) return null
            val scaled = whole * 100uL
            if (scaled > ULong.MAX_VALUE - fraction) return null
            val magnitude = scaled + fraction

            return if (isNegative) {
                if (magnitude > MIN_MAGNITUDE) return null
                if (magnitude == MIN_MAGNITUDE) MIN else Money(-(magnitude.toLong()))
            } else {
                if (magnitude > Long.MAX_VALUE.toULong()) return null
                Money(magnitude.toLong())
            }
        }

        fun parseDecimal(text: String): Money =
            parseDecimalOrNull(text) ?: throw MoneyException.InvalidAmountText(text)
    }
}
