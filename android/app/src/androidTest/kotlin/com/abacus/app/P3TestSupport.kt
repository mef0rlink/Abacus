package com.abacus.app

import android.graphics.Bitmap
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.InMemoryThemePreferenceStore
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FixtureContract
import com.abacus.core.application.LedgerClock
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.ExpenseCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.min
import kotlinx.coroutines.Dispatchers

object P3TestSupport {
    private val dirCounter = AtomicInteger(0)

    fun createIsolatedComposition(
        testName: String,
        clock: LedgerClock = FixtureContract.fixedClock(),
        initialTheme: ThemeId = ThemeId.SYSTEM_NATIVE,
        seedPresetCategories: Boolean = true,
    ): AppComposition {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val dir = File(
            context.filesDir,
            "p3-test-${testName}-${dirCounter.incrementAndGet()}-${UUID.randomUUID()}",
        )
        if (dir.exists()) {
            dir.deleteRecursively()
        }
        dir.mkdirs()
        return AppComposition(
            ledgerDir = dir,
            clock = clock,
            themePreferenceStore = InMemoryThemePreferenceStore(initialTheme),
            seedPresetCategories = seedPresetCategories,
            ioDispatcher = Dispatchers.IO,
            computeDispatcher = Dispatchers.Default,
        )
    }

    suspend fun seedBudget(
        composition: AppComposition,
        id: String,
        name: String,
        amountCents: Long,
        startDate: LedgerDate,
        endDate: LedgerDate,
    ) {
        val now = composition.clock.now()
        val cmd = LedgerCommand.CreateBudget(
            CreateBudgetCommand(
                id = id,
                name = name,
                amount = Money(amountCents),
                startDate = startDate,
                endDate = endDate,
                occurredAt = now,
                recordedAt = now,
            ),
        )
        val prepared = composition.coordinator.prepare(cmd, idempotencyKey = "seed-$id")
        composition.coordinator.commit(prepared)
    }

    suspend fun seedExpense(
        composition: AppComposition,
        id: String,
        amountCents: Long,
        occurredAt: Instant,
        budgetIds: List<String>,
        note: String,
    ) {
        val cmd = LedgerCommand.RecordExpense(
            ExpenseCommand(
                id = id,
                amount = Money(amountCents),
                occurredAt = occurredAt,
                recordedAt = composition.clock.now(),
                budgetIds = budgetIds,
                note = note,
            ),
        )
        val prepared = composition.coordinator.prepare(cmd, idempotencyKey = "seed-$id")
        composition.coordinator.commit(prepared)
    }

    fun saveScreenshot(node: SemanticsNodeInteraction, fileName: String): File {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val outDir = File(context.getExternalFilesDir(null) ?: context.filesDir, "p3-screenshots")
        outDir.mkdirs()
        val outFile = File(outDir, fileName)
        val bitmap = node.captureToImage().asAndroidBitmap()
        FileOutputStream(outFile).use { fos ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, fos)
        }
        runCatching {
            val uiAuto = instrumentation.uiAutomation
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("mkdir -p /data/local/tmp/abacus-p3-screenshots"),
            ).use { it.readBytes() }
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("cp ${outFile.absolutePath} /data/local/tmp/abacus-p3-screenshots/$fileName"),
            ).use { it.readBytes() }
        }
        return outFile
    }

    @Composable
    fun ScaledViewport(
        widthDp: Int,
        heightDp: Int,
        content: @Composable () -> Unit,
    ) {
        BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
            val baseDensity = LocalDensity.current.density
            val maxW = constraints.maxWidth.toFloat()
            val maxH = constraints.maxHeight.toFloat()
            val fittedDensity = min(
                baseDensity,
                min(maxW / widthDp.toFloat(), maxH / heightDp.toFloat()),
            ).coerceAtLeast(0.5f)
            CompositionLocalProvider(
                LocalDensity provides Density(density = fittedDensity, fontScale = 1f),
            ) {
                Box(modifier = Modifier.size(widthDp.dp, heightDp.dp)) {
                    content()
                }
            }
        }
    }
}
