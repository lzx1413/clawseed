package dev.clawseed.demo.ui.persona

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import dev.clawseed.demo.ui.components.ClawSeedCard

// Muted accents stay close to the brand teal so adjacent personas feel like one set.
// Accents are picked by name hash modulo the list length.
private val PersonaPalette = listOf(
    Color(0xFF3D7083),
    Color(0xFF4B718E),
    Color(0xFF5E6F98),
    Color(0xFF756B91),
    Color(0xFF8B657F),
    Color(0xFF9A6B68),
    Color(0xFF927B5B),
    Color(0xFF667E67),
)

@Composable
fun personaAccentColor(name: String): Color {
    return PersonaPalette[Math.floorMod(name.hashCode(), PersonaPalette.size)]
}

@Composable
fun personaAccentColor(name: String, colorOverride: String?): Color {
    return parsePersonaColor(colorOverride) ?: personaAccentColor(name)
}

@Composable
fun personaContainerColor(name: String, colorOverride: String? = null): Color {
    return personaAccentColor(name, colorOverride).copy(alpha = 0.12f)
        .compositeOver(MaterialTheme.colorScheme.surfaceContainerLow)
}

@Composable
fun personaContentColor(name: String, colorOverride: String? = null): Color {
    return readablePersonaColor(personaAccentColor(name, colorOverride), personaContainerColor(name, colorOverride))
}

@Composable
fun personaCardColor(name: String, colorOverride: String? = null): Color =
    personaAccentColor(name, colorOverride).copy(alpha = 0.035f)
        .compositeOver(MaterialTheme.colorScheme.surfaceContainerLow)

@Composable
fun personaCardBrush(name: String, colorOverride: String? = null): Brush {
    val accent = personaAccentColor(name, colorOverride)
    val light = MaterialTheme.colorScheme.surface.luminance() > 0.5f
    val startAlpha = if (light) 0.12f else 0.20f
    val middleAlpha = if (light) 0.045f else 0.08f
    return Brush.linearGradient(
        0f to accent.copy(alpha = startAlpha),
        0.58f to accent.copy(alpha = middleAlpha),
        1f to Color.Transparent,
    )
}

@Composable
fun personaCardBorder(name: String, colorOverride: String? = null): Color {
    val light = MaterialTheme.colorScheme.surface.luminance() > 0.5f
    return personaAccentColor(name, colorOverride).copy(alpha = if (light) 0.32f else 0.48f)
}

@Composable
fun PersonaCard(
    name: String,
    colorOverride: String? = null,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    ClawSeedCard(
        modifier = modifier,
        borderColor = personaCardBorder(name, colorOverride),
        onClick = onClick,
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .background(personaCardBrush(name, colorOverride)),
        ) {
            Column(Modifier.fillMaxWidth(), content = content)
        }
    }
}

internal fun readablePersonaColor(accent: Color, background: Color): Color {
    val target = personaInitialColor(background)
    for (step in 0..20) {
        val candidate = lerp(accent, target, step / 20f)
        val lighter = maxOf(candidate.luminance(), background.luminance())
        val darker = minOf(candidate.luminance(), background.luminance())
        if ((lighter + 0.05f) / (darker + 0.05f) >= 4.5f) return candidate
    }
    return target
}

internal fun personaInitialColor(background: Color): Color =
    if (background.luminance() > 0.179f) Color.Black else Color.White

@Composable
fun PersonaDot(
    name: String,
    modifier: Modifier = Modifier.size(10.dp),
    showInitial: Boolean = false,
    avatar: String? = null,
    color: String? = null,
    initialFontSize: TextUnit = 12.sp,
    backgroundAlpha: Float = 1f,
) {
    val accentColor = personaAccentColor(name, color)
    val contentColor = personaInitialColor(accentColor)
    val dotHighlight = lerp(accentColor, Color.White, 0.16f)
    val dotShadow = lerp(accentColor, Color.Black, 0.14f)
    val context = LocalContext.current
    val avatarUri = remember(context, avatar) {
        avatar?.trim()?.takeIf { PersonaAvatarStorage.isAvatarUri(it) }?.let {
            runCatching { PersonaAvatarStorage.resolveAvatarUri(context, it) }.getOrNull()
        }
    }
    var avatarLoaded by remember(avatarUri) { mutableStateOf(false) }
    Box(
        modifier = modifier
            .clip(CircleShape)
            .background(Brush.linearGradient(listOf(
                dotHighlight.copy(alpha = backgroundAlpha),
                accentColor.copy(alpha = backgroundAlpha),
                dotShadow.copy(alpha = backgroundAlpha),
            ))),
        contentAlignment = Alignment.Center,
    ) {
        val label = avatar
            ?.trim()
            ?.takeIf { it.isNotEmpty() && !it.isLikelyImageUri() }
            ?: if (showInitial) personaInitial(name) else ""
        if (!avatarLoaded && label.isNotEmpty()) {
            Text(
                text = label.take(2),
                style = MaterialTheme.typography.labelMedium,
                fontSize = initialFontSize,
                fontWeight = FontWeight.Bold,
                color = contentColor,
                textAlign = TextAlign.Center,
            )
        }
        if (avatarUri != null) {
            // Coil decodes off the main thread and shares its memory cache
            // across history rows, including rows that leave and re-enter view.
            AsyncImage(
                model = avatarUri,
                onSuccess = { avatarLoaded = true },
                onError = { avatarLoaded = false },
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize().graphicsLayer { alpha = backgroundAlpha },
            )
        }
    }
}

private fun String.isLikelyImageUri(): Boolean =
    PersonaAvatarStorage.isAvatarUri(this)

private fun personaInitial(name: String): String {
    return name.trim().firstOrNull()?.uppercase() ?: "?"
}

private fun parsePersonaColor(value: String?): Color? {
    val hex = value?.trim()?.removePrefix("#") ?: return null
    if (hex.length != 6 || !hex.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) {
        return null
    }
    return Color(("FF$hex").toLong(16))
}
