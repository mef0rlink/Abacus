package com.abacus.core.domain

import java.time.DateTimeException
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.descriptors.element
import kotlinx.serialization.encoding.CompositeDecoder
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.encoding.decodeStructure
import kotlinx.serialization.encoding.encodeStructure

/**
 * Fixed ledger time zone (`Asia/Shanghai`) so accounting dates never drift with device time zone.
 */
object LedgerTimeZone {
    const val IDENTIFIER: String = "Asia/Shanghai"
    val ID: ZoneId = ZoneId.of(IDENTIFIER)
}

/**
 * Explicit failures raised when ledger date operations leave [LedgerDate.SUPPORTED_YEAR_RANGE].
 */
sealed class LocalDateException(message: String) : RuntimeException(message) {
    data class OutOfSupportedRange(val year: Int, val month: Int, val day: Int) :
        LocalDateException("date ${formatYmd(year, month, day)} is outside the supported ledger range")

    private companion object {
        fun formatYmd(year: Int, month: Int, day: Int): String {
            val yearText = if (year < 0) {
                "-${(-year).toString().padStart(4, '0')}"
            } else {
                year.toString().padStart(4, '0')
            }
            val monthText = month.toString().padStart(2, '0')
            val dayText = day.toString().padStart(2, '0')
            return "$yearText-$monthText-$dayText"
        }
    }
}

/**
 * Calendar date in the fixed ledger time zone with no time component.
 * Restricted to Gregorian years `1..9999`.
 */
@Serializable(with = LedgerDateSerializer::class)
data class LedgerDate(
    val year: Int,
    val month: Int,
    val day: Int,
) : Comparable<LedgerDate> {
    init {
        require(year in SUPPORTED_YEAR_RANGE) {
            "Year $year is outside supported ledger range $SUPPORTED_YEAR_RANGE"
        }
        try {
            LocalDate.of(year, month, day)
        } catch (e: DateTimeException) {
            throw IllegalArgumentException("Invalid ledger date $year-$month-$day", e)
        }
    }

    fun toJavaLocalDate(): LocalDate = LocalDate.of(year, month, day)

    override fun compareTo(other: LedgerDate): Int {
        val yearCmp = year.compareTo(other.year)
        if (yearCmp != 0) return yearCmp
        val monthCmp = month.compareTo(other.month)
        if (monthCmp != 0) return monthCmp
        return day.compareTo(other.day)
    }

    /**
     * `YYYY-MM-DD` representation independent of system Locale.
     */
    val iso8601: String
        get() {
            val yearText = year.toString().padStart(4, '0')
            val monthText = month.toString().padStart(2, '0')
            val dayText = day.toString().padStart(2, '0')
            return "$yearText-$monthText-$dayText"
        }

    fun startOfDay(): Instant = toJavaLocalDate().atStartOfDay(LedgerTimeZone.ID).toInstant()

    fun plusDays(days: Long): LedgerDate =
        try {
            val shifted = toJavaLocalDate().plusDays(days)
            if (shifted.year !in SUPPORTED_YEAR_RANGE) {
                throw LocalDateException.OutOfSupportedRange(year, month, day)
            }
            LedgerDate(shifted.year, shifted.monthValue, shifted.dayOfMonth)
        } catch (_: DateTimeException) {
            throw LocalDateException.OutOfSupportedRange(year, month, day)
        } catch (_: ArithmeticException) {
            throw LocalDateException.OutOfSupportedRange(year, month, day)
        }

    fun nextDay(): LedgerDate = plusDays(1L)

    fun previousDay(): LedgerDate = plusDays(-1L)

    fun daysSince(other: LedgerDate): Long =
        ChronoUnit.DAYS.between(other.toJavaLocalDate(), toJavaLocalDate())

    /**
     * Monday-based weekday index: Monday = 0 ... Sunday = 6.
     */
    val mondayBasedWeekdayIndex: Int
        get() = toJavaLocalDate().dayOfWeek.value - 1

    fun startOfWeek(): LedgerDate = plusDays(-mondayBasedWeekdayIndex.toLong())

    fun startOfMonth(): LedgerDate = LedgerDate(year, month, 1)

    fun startOfNextMonth(): LedgerDate {
        if (month == 12) {
            if (year + 1 !in SUPPORTED_YEAR_RANGE) {
                throw LocalDateException.OutOfSupportedRange(year, month, day)
            }
            return LedgerDate(year + 1, 1, 1)
        }
        return LedgerDate(year, month + 1, 1)
    }

    fun endOfMonth(): LedgerDate = startOfNextMonth().previousDay()

    companion object {
        val SUPPORTED_YEAR_RANGE: IntRange = 1..9999

        fun ofOrNull(year: Int, month: Int, day: Int): LedgerDate? {
            if (year !in SUPPORTED_YEAR_RANGE) return null
            return try {
                LocalDate.of(year, month, day)
                LedgerDate(year, month, day)
            } catch (_: DateTimeException) {
                null
            }
        }

        fun parseIsoOrNull(iso8601: String): LedgerDate? {
            val parts = iso8601.split('-')
            if (parts.size != 3) return null
            if (parts.any { it.isEmpty() || !it.all { ch -> ch in '0'..'9' } }) return null
            val year = parts[0].toIntOrNull() ?: return null
            val month = parts[1].toIntOrNull() ?: return null
            val day = parts[2].toIntOrNull() ?: return null
            return ofOrNull(year, month, day)
        }

        fun fromInstant(instant: Instant): LedgerDate {
            val local = try {
                instant.atZone(LedgerTimeZone.ID).toLocalDate()
            } catch (_: DateTimeException) {
                throw LocalDateException.OutOfSupportedRange(0, 0, 0)
            }
            return fromJavaLocalDate(local)
        }

        fun fromJavaLocalDate(date: LocalDate): LedgerDate {
            if (date.year !in SUPPORTED_YEAR_RANGE) {
                throw LocalDateException.OutOfSupportedRange(
                    year = date.year,
                    month = date.monthValue,
                    day = date.dayOfMonth,
                )
            }
            return LedgerDate(date.year, date.monthValue, date.dayOfMonth)
        }
    }
}

/**
 * Custom serializer validating decoded calendar components so corrupt JSON cannot construct an invalid [LedgerDate].
 */
object LedgerDateSerializer : KSerializer<LedgerDate> {
    override val descriptor: SerialDescriptor = buildClassSerialDescriptor("LedgerDate") {
        element<Int>("year")
        element<Int>("month")
        element<Int>("day")
    }

    override fun serialize(encoder: Encoder, value: LedgerDate) {
        encoder.encodeStructure(descriptor) {
            encodeIntElement(descriptor, 0, value.year)
            encodeIntElement(descriptor, 1, value.month)
            encodeIntElement(descriptor, 2, value.day)
        }
    }

    override fun deserialize(decoder: Decoder): LedgerDate {
        var year: Int? = null
        var month: Int? = null
        var day: Int? = null
        decoder.decodeStructure(descriptor) {
            while (true) {
                when (val index = decodeElementIndex(descriptor)) {
                    0 -> year = decodeIntElement(descriptor, 0)
                    1 -> month = decodeIntElement(descriptor, 1)
                    2 -> day = decodeIntElement(descriptor, 2)
                    CompositeDecoder.DECODE_DONE -> break
                    else -> throw SerializationException("Unexpected field index $index for LedgerDate")
                }
            }
        }
        val y = year ?: throw SerializationException("Missing year")
        val m = month ?: throw SerializationException("Missing month")
        val d = day ?: throw SerializationException("Missing day")
        return LedgerDate.ofOrNull(y, m, d)
            ?: throw SerializationException("Invalid ledger date $y-$m-$d")
    }
}

/**
 * Inclusive `[start, end]` date range used by budgets, with half-open `[start, end+1)` helper for statistics queries.
 */
@Serializable
data class LedgerDateRange(
    val start: LedgerDate,
    val end: LedgerDate,
) {
    init {
        if (start > end) {
            throw LedgerInvariantViolation.InvalidDateRange(start = start, end = end)
        }
    }

    fun halfOpenEnd(): LedgerDate = end.nextDay()

    operator fun contains(date: LedgerDate): Boolean = date in start..end

    fun containsHalfOpen(date: LedgerDate): Boolean {
        if (date < start) return false
        return date < halfOpenEnd()
    }

    fun overlaps(other: LedgerDateRange): Boolean =
        start <= other.end && other.start <= end
}

/**
 * Separates user-reported instant ([occurredAt]), fixed Asia/Shanghai [accountingDate], and write instant ([recordedAt]).
 */
data class LedgerTimestamps(
    val occurredAt: Instant,
    val accountingDate: LedgerDate,
    val recordedAt: Instant,
) {
    init {
        val expected = LedgerDate.fromInstant(occurredAt)
        require(accountingDate == expected) {
            "accountingDate ${accountingDate.iso8601} does not match occurredAt projection ${expected.iso8601}"
        }
    }

    fun recordedDate(): LedgerDate = LedgerDate.fromInstant(recordedAt)

    companion object {
        fun create(occurredAt: Instant, recordedAt: Instant): LedgerTimestamps =
            LedgerTimestamps(
                occurredAt = occurredAt,
                accountingDate = LedgerDate.fromInstant(occurredAt),
                recordedAt = recordedAt,
            )
    }
}
