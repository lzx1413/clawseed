package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.text.contextmenu.builder.item
import androidx.compose.foundation.text.contextmenu.data.TextContextMenuItem
import androidx.compose.foundation.text.contextmenu.data.TextContextMenuKeys
import androidx.compose.foundation.text.contextmenu.modifier.appendTextContextMenuComponents
import androidx.compose.foundation.text.contextmenu.modifier.filterTextContextMenuComponents
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import dev.clawseed.demo.R
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Adds **Quote** to the text-selection menu of an assistant message.
 *
 * Compose does not hand a selection menu item the selected text, so the quote action first
 * runs the menu's own copy item (which copies the selection) and then reads the clipboard.
 */
@Composable
internal fun Modifier.quoteContextMenuItem(onQuote: ((String) -> Unit)?): Modifier {
    if (onQuote == null) return this
    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    val label = stringResource(R.string.msg_quote)
    val currentQuote by rememberUpdatedState(onQuote)
    // The copy item exists only in the menu's data, so keep the instance the filter sees.
    val copyItem = remember { arrayOfNulls<TextContextMenuItem>(1) }

    return this
        .filterTextContextMenuComponents { component ->
            if (component is TextContextMenuItem && component.key == TextContextMenuKeys.CopyKey) {
                copyItem[0] = component
            }
            true
        }
        .appendTextContextMenuComponents {
            item(QuoteItemKey, label) {
                copyItem[0]?.onClick?.invoke(this)
                scope.launch {
                    // The copy callback writes to the clipboard; give it a beat.
                    delay(80)
                    val selected = clipboard.getText()?.text
                    if (!selected.isNullOrBlank()) currentQuote(selected)
                }
            }
        }
}

private val QuoteItemKey = Any()

/** Quote [quoted] as a Markdown block, appended to the current draft. */
internal fun appendQuote(current: String, quoted: String): String {
    val lines = quoted.trim().lines().filter { it.isNotEmpty() }
    if (lines.isEmpty()) return current
    val block = lines.joinToString("\n") { line -> "> $line" }
    return when {
        current.isBlank() -> "$block\n\n"
        else -> current.trimEnd() + "\n\n$block\n\n"
    }
}
