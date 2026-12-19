package com.abacus.data.storage

import java.io.File
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.temporal.TemporalAdjusters
import java.util.Locale
import java.util.UUID

object BackupRetention {
    private const val AUTO_PREFIX = "abacus-auto-"
    private const val SAFETY_PREFIX = "abacus-safety-"
    private const val BACKUP_SUFFIX = ".abacusbackup"
    private const val EXPECTED_AUTO_NAME_LENGTH = 78

    private val SHANGHAI_ZONE: ZoneId = ZoneId.of("Asia/Shanghai")
    private val UTC_TIMESTAMP_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("yyyyMMdd'T'HHmmss'Z'", Locale.US)

    fun fileName(
        at: Instant,
        safety: Boolean = false,
        uuid: String = UUID.randomUUID().toString(),
    ): String {
        val stamp = UTC_TIMESTAMP_FORMATTER.format(at.atOffset(ZoneOffset.UTC))
        val prefix = if (safety) SAFETY_PREFIX else AUTO_PREFIX
        return "$prefix$stamp-$uuid$BACKUP_SUFFIX"
    }

    fun <T> itemsToDelete(entries: List<Pair<T, String>>): List<T> {
        data class Candidate<T>(
            val handle: T,
            val timestamp: Instant,
        )

        val candidates = entries.mapNotNull { (handle, name) ->
            val parsed = parseAutoBackupTimestamp(name) ?: return@mapNotNull null
            Candidate(handle = handle, timestamp = parsed)
        }.sortedByDescending { it.timestamp }

        val keptDays = HashSet<LocalDate>(7)
        val keptWeeks = HashSet<LocalDate>(4)
        val keepIndices = HashSet<Int>(11)

        candidates.forEachIndexed { index, candidate ->
            val shanghaiDate = candidate.timestamp.atZone(SHANGHAI_ZONE).toLocalDate()
            var shouldKeep = false
            if (keptDays.size < 7 && keptDays.add(shanghaiDate)) {
                shouldKeep = true
            }
            val weekStart = shanghaiDate.with(TemporalAdjusters.previousOrSame(DayOfWeek.MONDAY))
            if (keptWeeks.size < 4 && keptWeeks.add(weekStart)) {
                shouldKeep = true
            }
            if (shouldKeep) {
                keepIndices.add(index)
            }
        }

        return candidates.mapIndexedNotNull { index, candidate ->
            if (index in keepIndices) null else candidate.handle
        }
    }

    fun prune(directory: File) {
        val files = directory.listFiles()?.filter { it.isFile } ?: return
        val victims = itemsToDelete(files.map { it to it.name })
        for (victim in victims) {
            victim.delete()
        }
    }

    private fun parseAutoBackupTimestamp(name: String): Instant? {
        if (!name.startsWith(AUTO_PREFIX) ||
            !name.endsWith(BACKUP_SUFFIX) ||
            name.length != EXPECTED_AUTO_NAME_LENGTH
        ) {
            return null
        }
        val stampStart = AUTO_PREFIX.length
        val stampEnd = stampStart + 16
        if (name[stampEnd] != '-') return null
        val uuidStart = stampEnd + 1
        val uuidEnd = uuidStart + 36
        if (uuidEnd + BACKUP_SUFFIX.length != name.length) return null
        val uuidPart = name.substring(uuidStart, uuidEnd)
        if (runCatching { UUID.fromString(uuidPart) }.isFailure) return null
        val stampPart = name.substring(stampStart, stampEnd)
        return runCatching {
            LocalDateTime.parse(stampPart, UTC_TIMESTAMP_FORMATTER).toInstant(ZoneOffset.UTC)
        }.getOrNull()
    }
}
