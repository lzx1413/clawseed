package dev.clawseed.demo.ui.components

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

/** Filled archive-box icon (not part of material-icons-core). */
internal val ClawSeedArchiveIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Archive",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(20.54f, 5.23f)
            lineTo(19.15f, 3.55f)
            curveTo(18.88f, 3.21f, 18.47f, 3f, 18f, 3f)
            horizontalLineTo(6f)
            curveTo(5.53f, 3f, 5.12f, 3.21f, 4.84f, 3.55f)
            lineTo(3.46f, 5.23f)
            curveTo(3.17f, 5.57f, 3f, 6.02f, 3f, 6.5f)
            verticalLineTo(19f)
            curveTo(3f, 20.1f, 3.9f, 21f, 5f, 21f)
            horizontalLineTo(19f)
            curveTo(20.1f, 21f, 21f, 20.1f, 21f, 19f)
            verticalLineTo(6.5f)
            curveTo(21f, 6.02f, 20.83f, 5.57f, 20.54f, 5.23f)
            close()
            moveTo(12f, 17.5f)
            lineTo(6.5f, 12f)
            horizontalLineTo(10f)
            verticalLineTo(10f)
            horizontalLineTo(14f)
            verticalLineTo(12f)
            horizontalLineTo(17.5f)
            lineTo(12f, 17.5f)
            close()
            moveTo(5.12f, 5f)
            lineTo(5.93f, 4f)
            horizontalLineTo(18f)
            lineTo(18.94f, 5f)
            horizontalLineTo(5.12f)
            close()
        }
    }.build()
}

/** Filled unarchive-box icon (not part of material-icons-core). */
internal val ClawSeedUnarchiveIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Unarchive",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(20.55f, 5.22f)
            lineTo(19.16f, 3.54f)
            curveTo(18.88f, 3.21f, 18.47f, 3f, 18f, 3f)
            horizontalLineTo(6f)
            curveTo(5.53f, 3f, 5.12f, 3.21f, 4.85f, 3.55f)
            lineTo(3.46f, 5.22f)
            curveTo(3.17f, 5.57f, 3f, 6.01f, 3f, 6.5f)
            verticalLineTo(19f)
            curveTo(3f, 20.1f, 3.9f, 21f, 5f, 21f)
            horizontalLineTo(19f)
            curveTo(20.1f, 21f, 21f, 20.1f, 21f, 19f)
            verticalLineTo(6.5f)
            curveTo(21f, 6.01f, 20.83f, 5.57f, 20.55f, 5.22f)
            close()
            moveTo(12f, 9.5f)
            lineTo(17.5f, 15f)
            horizontalLineTo(14f)
            verticalLineTo(17f)
            horizontalLineTo(10f)
            verticalLineTo(15f)
            horizontalLineTo(6.5f)
            lineTo(12f, 9.5f)
            close()
            moveTo(5.12f, 5f)
            lineTo(5.94f, 4f)
            horizontalLineTo(18f)
            lineTo(18.93f, 5f)
            horizontalLineTo(5.12f)
            close()
        }
    }.build()
}
