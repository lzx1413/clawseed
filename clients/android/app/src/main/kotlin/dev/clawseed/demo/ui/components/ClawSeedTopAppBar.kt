package dev.clawseed.demo.ui.components

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.pageTitle

/** True when the app is rendered as a tablet two-pane layout. */
val LocalTwoPaneLayout = staticCompositionLocalOf { false }

/** Page titles may grow with the user's font size instead of clipping inside a fixed bar. */
@Composable
fun ClawSeedTopAppBar(
    title: @Composable () -> Unit,
    navigationIcon: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
) {
    val rowContent: @Composable RowScope.() -> Unit = {
        navigationIcon()
        Box(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            ProvideTextStyle(MaterialTheme.typography.pageTitle, title)
        }
        Row(verticalAlignment = Alignment.CenterVertically, content = actions)
    }
    if (LocalTwoPaneLayout.current) {
        // In the detail pane a full-width chrome rectangle reads as a heavy
        // block next to the rounded side panel. Float the bar instead.
        GlassContainer(
            modifier = Modifier
                .fillMaxWidth()
                .windowInsetsPadding(
                    WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
                )
                .padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
            level = GlassLevel.Chrome,
            shape = ClawSeedShapes.Card,
        ) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                content = rowContent,
            )
        }
    } else {
        GlassContainer(level = GlassLevel.Chrome, shape = RectangleShape) {
            Row(
                Modifier.fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                    .heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                content = rowContent,
            )
        }
    }
}
