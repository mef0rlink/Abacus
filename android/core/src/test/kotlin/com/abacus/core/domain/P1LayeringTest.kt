package com.abacus.core.domain

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Static layering and numeric purity enforcement for `com.abacus.core.domain`:
 * - Domain never references `com.abacus.core.application` or application-only symbols.
 * - Domain never uses `Float` or `Double`.
 * - `ChangePlan.kt` and `ImpactPlanner.kt` reside in Domain so planner never depends on Application.
 */
class P1LayeringTest {
    private fun domainDir(): File {
        val fixtureProp = System.getProperty("abacus.fixtureFile")
        if (!fixtureProp.isNullOrBlank()) {
            val candidate = File(fixtureProp).parentFile.parentFile.resolve("core/src/main/kotlin/com/abacus/core/domain")
            if (candidate.isDirectory) return candidate
        }
        return File("src/main/kotlin/com/abacus/core/domain")
    }

    @Test
    fun domainRemainsIsolatedAndFloatFree() {
        val dir = domainDir()
        assertTrue("Expected domain directory at ${dir.absolutePath}", dir.isDirectory)

        val ktFiles = dir.walkTopDown().filter { it.isFile && it.extension == "kt" }.sortedBy { it.name }.toList()
        assertTrue("Expected domain Kotlin source files", ktFiles.isNotEmpty())

        val floatRegex = Regex("""\b(Float|Double)\b""")
        val forbiddenTokens = listOf("com.abacus.core.application", "LedgerErrorCode", "FixtureContract", "LedgerClock")

        for (file in ktFiles) {
            val code = stripComments(file.readText())
            for (token in forbiddenTokens) {
                assertFalse(
                    "${file.name} must not reference Application type/package '$token'",
                    code.contains(token),
                )
            }
            assertFalse(
                "${file.name} must not use Float or Double",
                floatRegex.containsMatchIn(code),
            )
        }

        val fileNames = ktFiles.map { it.name }.toSet()
        assertTrue("ChangePlan.kt must live in domain/", "ChangePlan.kt" in fileNames)
        assertTrue("ImpactPlanner.kt must live in domain/", "ImpactPlanner.kt" in fileNames)
    }

    private fun stripComments(source: String): String {
        val sb = StringBuilder(source.length)
        var i = 0
        var blockDepth = 0
        var inLineComment = false
        while (i < source.length) {
            val c = source[i]
            val next = if (i + 1 < source.length) source[i + 1] else '\u0000'
            when {
                inLineComment -> {
                    if (c == '\n') {
                        inLineComment = false
                        sb.append(c)
                    }
                    i += 1
                }
                blockDepth > 0 -> {
                    if (c == '/' && next == '*') {
                        blockDepth += 1
                        i += 2
                    } else if (c == '*' && next == '/') {
                        blockDepth -= 1
                        i += 2
                    } else {
                        if (c == '\n') sb.append(c)
                        i += 1
                    }
                }
                c == '/' && next == '/' -> {
                    inLineComment = true
                    i += 2
                }
                c == '/' && next == '*' -> {
                    blockDepth = 1
                    i += 2
                }
                else -> {
                    sb.append(c)
                    i += 1
                }
            }
        }
        return sb.toString()
    }
}
