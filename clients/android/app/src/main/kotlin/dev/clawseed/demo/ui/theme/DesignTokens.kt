package dev.clawseed.demo.ui.theme

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.SpringSpec
import androidx.compose.animation.core.spring
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.shadow.Shadow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp

object ClawSeedShapes {
    val Micro = RoundedCornerShape(4.dp)
    val Compact = RoundedCornerShape(6.dp)
    val Field = RoundedCornerShape(14.dp)
    val Card = RoundedCornerShape(20.dp)
    val Pill = RoundedCornerShape(50)
    val Small = RoundedCornerShape(10.dp)
    val Medium = RoundedCornerShape(16.dp)
    val Large = RoundedCornerShape(24.dp)
    val Input = RoundedCornerShape(28.dp)
    val Content = RoundedCornerShape(8.dp)
    val Media = RoundedCornerShape(12.dp)
    val UserBubble = RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp)
    val Sheet = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp)
}

object ClawSeedSpacing {
    val Tiny = 4.dp
    val Small = 8.dp
    val Medium = 12.dp
    val Page = 16.dp
    val Large = 20.dp
    val Group = 24.dp
    val Huge = 32.dp
    val ChipVertical = 10.dp
    val ButtonHorizontal = 24.dp
    val ButtonVertical = 12.dp
}
object ClawSeedSizes {
    val TouchTarget = 48.dp
    val Button = 50.dp
    val Row = 52.dp
    val TwoLineRow = 64.dp
    val IconSlot = 32.dp
}
object ClawSeedShadows {
    // Keep the halo centered: elevation shadows shift with screen position.
    val FloatingControl = Shadow(
        radius = 4.dp,
        color = Color.Black.copy(alpha = 0.12f),
        offset = DpOffset.Zero,
    )
    val FloatingInput = Shadow(
        radius = 2.dp,
        color = Color.Black.copy(alpha = 0.08f),
        offset = DpOffset.Zero,
    )
}
/**
 * Motion tokens: short, quiet, and follow-the-finger. Feedback stays under
 * 160 ms so it reads as immediate; structural moves take 240–340 ms so their
 * direction is legible. Springs give sliders and thumbs a small settling
 * overshoot without feeling bouncy.
 */
object ClawSeedMotion {
    const val Press = 100
    const val Quick = 160
    const val State = 150
    const val Standard = 240
    const val Expand = 250
    const val Sheet = 300
    const val Emphasized = 340
    const val Theme = 320

    /** M3 standard easing: fast out, slow in. */
    val StandardEasing = CubicBezierEasing(0.4f, 0f, 0.2f, 1f)

    /** Long-tail deceleration for things that slide and settle. */
    val GlideEasing = CubicBezierEasing(0.32f, 0.72f, 0f, 1f)

    /** Selected pill/thumb settles with a barely visible overshoot. */
    fun <T> thumbSpring(): SpringSpec<T> = spring(dampingRatio = 0.78f, stiffness = 380f)

    /** Press feedback: quick down, no overshoot. */
    fun <T> pressSpring(): SpringSpec<T> = spring(dampingRatio = 0.68f, stiffness = 600f)

    /** Selected swatch ring/check pops in. */
    fun <T> selectSpring(): SpringSpec<T> = spring(dampingRatio = 0.64f, stiffness = 420f)
}
