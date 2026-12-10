package dev.clawseed.demo.ui.components

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R

/** True when the app is rendered as a tablet two-pane layout. */
val LocalTwoPaneLayout = staticCompositionLocalOf { false }

private val BarHeight = 64.dp

/** Scroll distance in px from the top of the list; pages without a back stack pass 0. */
fun LazyListState.pageScrollOffsetPx(): Float =
    if (firstVisibleItemIndex == 0) firstVisibleItemScrollOffset.toFloat() else Float.MAX_VALUE

/** Scroll distance in px from the top of a plain scrolling column. */
fun ScrollState.pageScrollOffsetPx(): Float = value.toFloat()

/**
 * The bar of a secondary page: no slab.
 *
 * A glass back button floats top-left, the page title is a large headline at
 * the top of the content, and once [scrollOffsetPx] passes that headline a
 * compact title fades into the bar. The bar draws nothing at rest, so the page
 * backdrop runs unbroken behind the back button.
 */
@Composable
fun ClawSeedPageBar(
    title: String,
    scrollOffsetPx: () -> Float,
    onBack: (() -> Unit)? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val offset = remember { derivedStateOf { scrollOffsetPx() } }
    val density = LocalDensity.current
    val fadeInPx = with(density) { 32.dp.toPx() }
    val fadeSpanPx = with(density) { 56.dp.toPx() }
    val background = MaterialTheme.colorScheme.background
    val scrim = remember(background) {
        Brush.verticalGradient(listOf(background, background.copy(alpha = 0f)))
    }
    Box(Modifier.fillMaxWidth()) {
        // Content scrolls under the floating bar; soften it while scrolled.
        Box(
            Modifier.matchParentSize()
                .graphicsLayer { alpha = (offset.value / fadeInPx).coerceIn(0f, 1f) }
                .background(scrim),
        )
        Row(
            Modifier.fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .heightIn(min = BarHeight).padding(horizontal = 4.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onBack != null) {
                ClawSeedBarIconButton(onClick = onBack, contentDescription = stringResource(R.string.common_back)) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = null)
                }
            }
            Text(
                title,
                Modifier.weight(1f).padding(start = 12.dp).graphicsLayer {
                    alpha = ((offset.value - fadeInPx) / fadeSpanPx).coerceIn(0f, 1f)
                },
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                content = actions,
            )
        }
    }
}

/** A floating glass icon button for the page bar, matching the back button. */
@Composable
fun ClawSeedBarIconButton(
    onClick: () -> Unit,
    contentDescription: String? = null,
    enabled: Boolean = true,
    content: @Composable () -> Unit,
) {
    GlassContainer(level = GlassLevel.Chrome, shape = CircleShape) {
        ClawSeedIconButton(
            onClick = onClick,
            enabled = enabled,
            contentDescription = contentDescription,
            content = content,
        )
    }
}

/**
 * The large title at the top of a secondary page's content. It fades out as it
 * scrolls away; [ClawSeedPageBar] brings in the compact title at the same pace.
 */
@Composable
fun ClawSeedPageTitle(
    title: String,
    scrollOffsetPx: () -> Float,
    modifier: Modifier = Modifier,
) {
    val offset = remember { derivedStateOf { scrollOffsetPx() } }
    val fadePx = with(LocalDensity.current) { 88.dp.toPx() }
    Text(
        title,
        modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp).graphicsLayer {
            alpha = (1f - offset.value / fadePx).coerceIn(0f, 1f)
        },
        style = MaterialTheme.typography.headlineMedium,
    )
}
