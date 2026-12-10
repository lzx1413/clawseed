package dev.clawseed.demo.ui.feel

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext

/** Plays the app's haptics; the default does nothing. */
interface Feel {
    fun play(haptic: Haptic)

    object None : Feel {
        override fun play(haptic: Haptic) = Unit
    }
}

val LocalFeel = staticCompositionLocalOf<Feel> { Feel.None }

/**
 * Provides the Android player to the tree below. [enabled] comes from the
 * "Haptic feedback" setting (off by default) and is read on every play, so the
 * switch takes effect without rebuilding the controller.
 */
@Composable
fun ProvideFeel(enabled: Boolean, content: @Composable () -> Unit) {
    val context = LocalContext.current.applicationContext
    val enabledNow = rememberUpdatedState(enabled)
    val controller = remember(context) { FeelController(context) { enabledNow.value } }
    DisposableEffect(controller) { onDispose { controller.cancel() } }
    CompositionLocalProvider(LocalFeel provides controller, content = content)
}
