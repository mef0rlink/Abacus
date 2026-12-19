package com.abacus.app.theme

import android.content.Context
import android.database.ContentObserver
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

object MotionTokens {
    const val PAGE_DURATION_MS: Int = 220
    const val INTERMEDIATE_DURATION_MS: Int = 120
    const val UPDATE_DURATION_MS: Int = 180
    const val REDUCED_FADE_DURATION_MS: Int = 100
    const val HORIZONTAL_OFFSET_DP: Int = 12
}

/**
 * Interruptible value-scoped motion policy honoring system `ANIMATOR_DURATION_SCALE`.
 */
@Immutable
data class MotionPolicy(
    val animatorDurationScale: Float = 1f,
    val forceDisableAnimations: Boolean = false,
) {
    val reduceMotion: Boolean
        get() = forceDisableAnimations || animatorDurationScale <= 0f

    val pageDurationMs: Int
        get() = when {
            forceDisableAnimations -> 0
            reduceMotion -> MotionTokens.REDUCED_FADE_DURATION_MS
            else -> MotionTokens.PAGE_DURATION_MS
        }

    val intermediateDurationMs: Int
        get() = when {
            forceDisableAnimations -> 0
            reduceMotion -> MotionTokens.REDUCED_FADE_DURATION_MS
            else -> MotionTokens.INTERMEDIATE_DURATION_MS
        }

    val updateDurationMs: Int
        get() = when {
            forceDisableAnimations -> 0
            reduceMotion -> MotionTokens.REDUCED_FADE_DURATION_MS
            else -> MotionTokens.UPDATE_DURATION_MS
        }

    val horizontalOffsetDp: Int
        get() = if (reduceMotion) 0 else MotionTokens.HORIZONTAL_OFFSET_DP

    val allowsTranslation: Boolean
        get() = !reduceMotion

    val usesSpring: Boolean
        get() = false

    fun pageContentTransform(
        direction: Int,
        density: Density,
    ): ContentTransform {
        val duration = pageDurationMs
        if (duration <= 0) {
            return fadeIn(animationSpec = tween(durationMillis = 0)) togetherWith
                fadeOut(animationSpec = tween(durationMillis = 0))
        }
        val fadeSpec = tween<Float>(durationMillis = duration, easing = FastOutSlowInEasing)
        if (!allowsTranslation || direction == 0) {
            return fadeIn(animationSpec = fadeSpec) togetherWith fadeOut(animationSpec = fadeSpec)
        }
        val offsetPx = with(density) { horizontalOffsetDp.dp.toPx().roundToInt() }
        val sign = if (direction > 0) 1 else -1
        val slideSpec = tween<androidx.compose.ui.unit.IntOffset>(
            durationMillis = duration,
            easing = FastOutSlowInEasing,
        )
        return (fadeIn(animationSpec = fadeSpec) + slideInHorizontally(animationSpec = slideSpec) { sign * offsetPx }) togetherWith
            (fadeOut(animationSpec = fadeSpec) + slideOutHorizontally(animationSpec = slideSpec) { -sign * offsetPx })
    }

    companion object {
        val Standard = MotionPolicy(animatorDurationScale = 1f)
        val Reduced = MotionPolicy(animatorDurationScale = 0f)
    }
}

val LocalMotionPolicy = staticCompositionLocalOf { MotionPolicy.Standard }

fun readSystemAnimatorDurationScale(context: Context): Float =
    runCatching {
        Settings.Global.getFloat(
            context.contentResolver,
            Settings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        )
    }.getOrDefault(1f)

@Composable
fun rememberSystemAnimatorDurationScale(): Float {
    val context = LocalContext.current
    var scale by remember(context) {
        mutableFloatStateOf(readSystemAnimatorDurationScale(context))
    }
    DisposableEffect(context) {
        val resolver = context.contentResolver
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                scale = readSystemAnimatorDurationScale(context)
            }
        }
        val uri = Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE)
        runCatching {
            resolver.registerContentObserver(uri, false, observer)
        }
        onDispose {
            runCatching { resolver.unregisterContentObserver(observer) }
        }
    }
    return scale
}

@Composable
fun rememberMotionPolicy(
    scaleOverride: Float? = null,
    forceDisableAnimations: Boolean = false,
): MotionPolicy {
    val observedScale = scaleOverride ?: rememberSystemAnimatorDurationScale()
    return remember(observedScale, forceDisableAnimations) {
        MotionPolicy(
            animatorDurationScale = observedScale,
            forceDisableAnimations = forceDisableAnimations,
        )
    }
}
