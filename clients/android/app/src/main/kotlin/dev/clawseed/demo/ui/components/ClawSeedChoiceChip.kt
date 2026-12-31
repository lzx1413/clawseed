package dev.clawseed.demo.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.theme.*

enum class ChoiceType { Single, Multiple, Information }

@Composable
fun ClawSeedChoiceChip(selected: Boolean, onClick: () -> Unit, label: @Composable () -> Unit,
    modifier: Modifier = Modifier, enabled: Boolean = true, choiceType: ChoiceType = ChoiceType.Single,
    leadingIcon: (@Composable () -> Unit)? = null, trailingIcon: (@Composable () -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed && enabled && choiceType != ChoiceType.Information) 0.96f else 1f,
        animationSpec = ClawSeedMotion.pressSpring(),
        label = "chipPress",
    )
    val containerColor by animateColorAsState(
        targetValue = if (selected) colors.primaryContainer else colors.surfaceContainerLow,
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "chipContainer",
    )
    val contentColor by animateColorAsState(
        targetValue = (if (selected) colors.onPrimaryContainer else colors.onSurfaceVariant)
            .let { if (enabled) it else it.copy(alpha = 0.38f) },
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "chipContent",
    )
    val borderColor by animateColorAsState(
        targetValue = if (selected) colors.selectedBorder else colors.outlineVariant,
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "chipBorder",
    )
    val selection = when (choiceType) {
        ChoiceType.Information -> Modifier
        ChoiceType.Single -> Modifier.selectable(
            selected = selected,
            interactionSource = interaction,
            indication = LocalIndication.current,
            enabled = enabled,
            role = Role.RadioButton,
            onClick = onClick,
        )
        ChoiceType.Multiple -> Modifier.toggleable(
            value = selected,
            interactionSource = interaction,
            indication = LocalIndication.current,
            enabled = enabled,
            role = Role.Checkbox,
            onValueChange = { onClick() },
        )
    }
    Surface(
        modifier = modifier
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
            }
            .heightIn(min = ClawSeedSizes.TouchTarget),
        shape = ClawSeedShapes.Pill,
        color = containerColor,
        contentColor = contentColor,
        border = BorderStroke(1.dp, borderColor),
    ) {
        Row(selection.padding(horizontal = ClawSeedSpacing.Page, vertical = ClawSeedSpacing.ChipVertical),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(ClawSeedSpacing.Small)) {
            if (choiceType == ChoiceType.Multiple && selected) Icon(Icons.Default.Check, null, Modifier.size(18.dp))
            else leadingIcon?.invoke()
            ProvideTextStyle(MaterialTheme.typography.labelLarge) { label() }
            trailingIcon?.invoke()
        }
    }
}
