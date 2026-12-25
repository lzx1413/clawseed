package dev.clawseed.demo.ui.chat.components

import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.view.doOnLayout
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.markdown.CodeFenceBlock
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.success
import java.io.ByteArrayInputStream
import kotlinx.coroutines.delay

/** Sandboxed HTML/SVG previews; see [SandboxedWebPreview]. */
internal const val MAX_WEB_DOCUMENT_BYTES = 256 * 1024

private const val WEB_PREVIEW_CSP =
    "default-src 'none'; img-src data: blob: https:; media-src data: blob: https:; " +
        "style-src 'unsafe-inline' https:; script-src 'unsafe-inline' https:; " +
        "font-src data: https:; connect-src https:; " +
        "frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

private val HEAD_TAG = Regex("<head(?:\\s[^>]*)?>", RegexOption.IGNORE_CASE)
private val HTML_TAG = Regex("<html(?:\\s[^>]*)?>", RegexOption.IGNORE_CASE)

/** `html` or `svg` for a fenced code info string, else null. */
internal fun webDocumentKind(language: String?): String? = when (language?.trim()?.lowercase()) {
    "html", "htm" -> "html"
    "svg" -> "svg"
    else -> null
}

/** Only HTTPS (plus inline data/blob/about) resources may load in a preview. */
internal fun isAllowedPreviewUrl(url: String): Boolean {
    val lower = url.trim().lowercase()
    return lower.startsWith("https://") ||
        lower.startsWith("data:") ||
        lower.startsWith("blob:") ||
        lower.startsWith("about:")
}

private fun headInjection(dark: Boolean): String {
    val color = if (dark) "#e6e6e6" else "#1b1b1b"
    return "<meta charset=\"utf-8\">" +
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">" +
        "<meta http-equiv=\"Content-Security-Policy\" content=\"$WEB_PREVIEW_CSP\">" +
        "<style>html,body{margin:0;padding:0;background:transparent;color:$color;" +
        "font-family:system-ui,-apple-system,sans-serif;}</style>"
}

/**
 * Wraps an HTML snippet/document with a restrictive CSP and a transparent base
 * style before it is handed to the sandboxed WebView. Network is also blocked
 * at the WebView level; CSP prevents external subresource loads and top-level
 * form/frame actions if a future WebView ignores that setting.
 */
internal fun buildSandboxedHtml(content: String, dark: Boolean): String {
    val injected = headInjection(dark)
    HEAD_TAG.find(content)?.let { match ->
        val at = match.range.last + 1
        return content.substring(0, at) + injected + content.substring(at)
    }
    HTML_TAG.find(content)?.let { match ->
        val at = match.range.last + 1
        return content.substring(0, at) + "<head>$injected</head>" + content.substring(at)
    }
    return "<!doctype html><html><head>$injected</head><body>$content</body></html>"
}

/**
 * Embeds an SVG inline so its own `<script>` (as well as CSS/SMIL animation)
 * can run inside the same HTTPS-only sandbox as HTML previews. XML declarations
 * and DOCTYPE are stripped because the markup is parsed as HTML.
 */
internal fun buildSandboxedSvg(svg: String, width: Int, height: Int, dark: Boolean): String {
    val w = width.coerceAtLeast(1)
    val h = height.coerceAtLeast(1)
    val cleaned = svg.trim()
        .replace(Regex("^<\\?xml[^>]*\\?>\\s*", RegexOption.IGNORE_CASE), "")
        .replace(Regex("^<!DOCTYPE[^>]*>\\s*", RegexOption.IGNORE_CASE), "")
    return "<!doctype html><html><head>${headInjection(dark)}" +
        "<style>html,body{margin:0;padding:0;background:transparent;overflow:hidden;}" +
        "body{width:${w}px;height:${h}px;box-sizing:border-box;padding:12px;display:flex;" +
        "align-items:center;justify-content:center;}" +
        "svg{max-width:100%;max-height:100%;width:auto;height:auto;display:block;}</style>" +
        "</head><body>$cleaned</body></html>"
}

/** Cap live preview WebViews so a long chat cannot create a pile of renderers. */
private object WebPreviewBudget {
    const val LIMIT = 4
    val active = mutableIntStateOf(0)
    fun tryAcquire(): Boolean {
        if (active.intValue >= LIMIT) return false
        active.intValue += 1
        return true
    }
    fun release() {
        if (active.intValue > 0) active.intValue -= 1
    }
}

/**
 * A WebView for HTML/SVG previews: only HTTPS (plus data/blob/about) resources
 * may load; file/content access, DOM storage, multiple windows, navigation and
 * JavaScript bridges stay disabled. Inline and external HTTPS JS/CSS run.
 * The WebView is created only while [enabled], on screen, and within the global
 * preview budget; otherwise a lightweight placeholder keeps the card height.
 */
@Composable
internal fun SandboxedWebPreview(
    kind: String,
    content: String,
    modifier: Modifier = Modifier,
    zoomable: Boolean = false,
    enabled: Boolean = true,
) {
    val dark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val rootView = LocalView.current
    var onScreen by remember { mutableStateOf(false) }
    BoxWithConstraints(
        modifier.onGloballyPositioned { coords ->
            val rootHeight = rootView.height.toFloat()
            val top = coords.positionInRoot().y
            val bottom = top + coords.size.height
            val visibleNow = rootHeight > 0f && bottom > 0f && top < rootHeight
            if (visibleNow != onScreen) onScreen = visibleNow
        },
    ) {
        val width = maxWidth.value.toInt().coerceAtLeast(1)
        val height = maxHeight.value.toInt().coerceAtLeast(1)
        val layoutWidth = if (kind == "svg") width else 0
        val layoutHeight = if (kind == "svg") height else 0
        val html = remember(kind, content, dark, layoutWidth, layoutHeight) {
            if (kind == "svg") buildSandboxedSvg(content, width, height, dark) else buildSandboxedHtml(content, dark)
        }
        var gone by remember(html) { mutableStateOf(false) }
        val visible = onScreen && enabled && !gone
        var granted by remember { mutableStateOf(false) }
        // Reading active subscribes this card to slot releases from other cards.
        val activeSlots = WebPreviewBudget.active.intValue
        LaunchedEffect(visible, activeSlots) {
            if (!visible) {
                if (granted) {
                    granted = false
                    WebPreviewBudget.release()
                }
                return@LaunchedEffect
            }
            if (!granted && WebPreviewBudget.tryAcquire()) granted = true
        }
        DisposableEffect(Unit) {
            onDispose {
                if (granted) {
                    granted = false
                    WebPreviewBudget.release()
                }
            }
        }
        if (gone) {
            Box(
                Modifier
                    .matchParentSize()
                    .background(MaterialTheme.colorScheme.surfaceVariant)
                    .clickable { gone = false },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(R.string.web_preview_closed),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(16.dp),
                )
            }
            return@BoxWithConstraints
        }
        if (!visible || !granted) {
            Box(Modifier.matchParentSize().background(MaterialTheme.colorScheme.surfaceVariant))
            return@BoxWithConstraints
        }
        val latestHtml by rememberUpdatedState(html)
        AndroidView(
            modifier = Modifier.matchParentSize(),
            factory = { viewContext ->
                WebView(viewContext).apply {
                    layoutParams = android.view.ViewGroup.LayoutParams(
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    setBackgroundColor(android.graphics.Color.TRANSPARENT)
                    settings.apply {
                        javaScriptEnabled = true
                        domStorageEnabled = false
                        databaseEnabled = false
                        allowFileAccess = false
                        allowContentAccess = false
                        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                        allowFileAccessFromFileURLs = false
                        allowUniversalAccessFromFileURLs = false
                        javaScriptCanOpenWindowsAutomatically = false
                        setSupportMultipleWindows(false)
                        loadsImagesAutomatically = true
                        mediaPlaybackRequiresUserGesture = true
                        cacheMode = WebSettings.LOAD_DEFAULT
                        setSupportZoom(zoomable)
                        builtInZoomControls = zoomable
                        displayZoomControls = false
                    }
                    webViewClient = object : WebViewClient() {
                        override fun shouldInterceptRequest(view: WebView?, request: WebResourceRequest?): WebResourceResponse? {
                            val url = request?.url?.toString() ?: return null
                            return if (isAllowedPreviewUrl(url)) null else blockedPreviewResponse()
                        }

                        override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean = true

                        @Suppress("DEPRECATION")
                        override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean = true

                        override fun onRenderProcessGone(view: WebView?, detail: RenderProcessGoneDetail?): Boolean {
                            gone = true
                            return true
                        }
                    }
                    doOnLayout { view ->
                        val webView = view as WebView
                        if (webView.tag != latestHtml) {
                            webView.tag = latestHtml
                            webView.loadDataWithBaseURL("about:blank", latestHtml, "text/html", "UTF-8", null)
                        }
                    }
                }
            },
            update = { webView ->
                if (webView.tag != html) {
                    webView.tag = html
                    webView.loadDataWithBaseURL("about:blank", html, "text/html", "UTF-8", null)
                }
            },
            onRelease = { webView ->
                webView.stopLoading()
                webView.removeAllViews()
                webView.destroy()
            },
        )
    }
}

private fun blockedPreviewResponse(): WebResourceResponse =
    WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))

/** A rendered tool-result or reply HTML/SVG document with a source toggle. */
@Composable
internal fun WebDocumentCard(
    kind: String,
    content: String,
    title: String? = null,
    modifier: Modifier = Modifier,
) {
    var source by remember(kind, content) { mutableStateOf(false) }
    var expanded by remember { mutableStateOf(false) }
    val label = title?.takeIf { it.isNotBlank() } ?: if (kind == "svg") "SVG" else "HTML"
    val previewLabel = stringResource(R.string.web_preview_preview)
    val sourceLabel = stringResource(R.string.web_preview_source)
    val fullScreenLabel = stringResource(R.string.web_preview_fullscreen)

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = ClawSeedShapes.Content,
        color = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Column(Modifier.fillMaxWidth()) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 4.dp),
            )
            if (source) {
                Box(
                    Modifier.fillMaxWidth().heightIn(max = 300.dp).verticalScroll(rememberScrollState()),
                ) {
                    CodeFenceBlock(
                        language = kind,
                        code = content,
                        modifier = Modifier.fillMaxWidth(),
                        showHeader = false,
                    )
                }
            } else {
                SandboxedWebPreview(
                    kind = kind,
                    content = content,
                    modifier = Modifier.fillMaxWidth().height(if (kind == "svg") 220.dp else 260.dp),
                    enabled = !expanded,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 8.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            ) {
                WebActionIcon(
                    icon = if (source) PreviewIcon else CodeIcon,
                    contentDescription = if (source) previewLabel else sourceLabel,
                    onClick = { source = !source },
                )
                WebCopyButton(content)
                WebActionIcon(
                    icon = FullscreenIcon,
                    contentDescription = fullScreenLabel,
                    onClick = { expanded = true },
                )
            }
        }
    }

    if (expanded) {
        Dialog(
            onDismissRequest = { expanded = false },
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = MaterialTheme.colorScheme.surface,
            ) {
                Column(Modifier.fillMaxSize().systemBarsPadding()) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                    if (source) {
                        Box(
                            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
                        ) {
                            CodeFenceBlock(
                                language = kind,
                                code = content,
                                modifier = Modifier.fillMaxWidth(),
                                showHeader = false,
                            )
                        }
                    } else {
                        SandboxedWebPreview(
                            kind = kind,
                            content = content,
                            modifier = Modifier.weight(1f).fillMaxWidth(),
                            zoomable = true,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 8.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    ) {
                        WebActionIcon(
                            icon = if (source) PreviewIcon else CodeIcon,
                            contentDescription = if (source) previewLabel else sourceLabel,
                            onClick = { source = !source },
                        )
                        WebCopyButton(content)
                        WebActionIcon(
                            icon = Icons.Default.Close,
                            contentDescription = stringResource(R.string.common_close),
                            onClick = { expanded = false },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WebActionIcon(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tint: Color = MaterialTheme.colorScheme.onSurfaceVariant,
) {
    Row(
        modifier = modifier
            .clip(ClawSeedShapes.Micro)
            .clickable(onClick = onClick)
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            modifier = Modifier.size(14.dp),
            tint = tint,
        )
    }
}

@Composable
private fun WebCopyButton(content: String, modifier: Modifier = Modifier) {
    var copied by remember(content) { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val copyLabel = stringResource(R.string.common_copy)
    val copiedLabel = stringResource(R.string.common_copied)
    LaunchedEffect(copied) {
        if (copied) {
            delay(2000)
            copied = false
        }
    }
    WebActionIcon(
        icon = if (copied) Icons.Default.Check else CopyIcon,
        contentDescription = if (copied) copiedLabel else copyLabel,
        tint = if (copied) MaterialTheme.colorScheme.success else MaterialTheme.colorScheme.onSurfaceVariant,
        onClick = {
            if (!copied) {
                copied = true
                clipboard.setText(AnnotatedString(content))
                android.widget.Toast.makeText(context, copiedLabel, android.widget.Toast.LENGTH_SHORT).show()
            }
        },
        modifier = modifier,
    )
}

private val CodeIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Code",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(9.4f, 16.6f)
            lineTo(4.8f, 12f)
            lineTo(9.4f, 7.4f)
            lineTo(8f, 6f)
            lineTo(2f, 12f)
            lineTo(8f, 18f)
            close()
            moveTo(14.6f, 16.6f)
            lineTo(19.2f, 12f)
            lineTo(14.6f, 7.4f)
            lineTo(16f, 6f)
            lineTo(22f, 12f)
            lineTo(16f, 18f)
            close()
        }
    }.build()
}

private val PreviewIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Preview",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(12f, 4.5f)
            curveTo(7f, 4.5f, 2.73f, 7.61f, 1f, 12f)
            curveTo(2.73f, 16.39f, 7f, 19.5f, 12f, 19.5f)
            curveTo(17f, 19.5f, 21.27f, 16.39f, 23f, 12f)
            curveTo(21.27f, 7.61f, 17f, 4.5f, 12f, 4.5f)
            close()
            moveTo(12f, 17f)
            curveTo(9.24f, 17f, 7f, 14.76f, 7f, 12f)
            curveTo(7f, 9.24f, 9.24f, 7f, 12f, 7f)
            curveTo(14.76f, 7f, 17f, 9.24f, 17f, 12f)
            curveTo(17f, 14.76f, 14.76f, 17f, 12f, 17f)
            close()
            moveTo(12f, 9f)
            curveTo(10.34f, 9f, 9f, 10.34f, 9f, 12f)
            curveTo(9f, 13.66f, 10.34f, 15f, 12f, 15f)
            curveTo(13.66f, 15f, 15f, 13.66f, 15f, 12f)
            curveTo(15f, 10.34f, 13.66f, 9f, 12f, 9f)
            close()
        }
    }.build()
}

private val FullscreenIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Fullscreen",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(7f, 14f)
            horizontalLineTo(5f)
            verticalLineTo(19f)
            horizontalLineTo(10f)
            verticalLineTo(17f)
            horizontalLineTo(7f)
            close()
            moveTo(5f, 10f)
            horizontalLineTo(7f)
            verticalLineTo(7f)
            horizontalLineTo(10f)
            verticalLineTo(5f)
            horizontalLineTo(5f)
            close()
            moveTo(17f, 17f)
            horizontalLineTo(14f)
            verticalLineTo(19f)
            horizontalLineTo(19f)
            verticalLineTo(14f)
            horizontalLineTo(17f)
            close()
            moveTo(14f, 5f)
            verticalLineTo(7f)
            horizontalLineTo(17f)
            verticalLineTo(10f)
            horizontalLineTo(19f)
            verticalLineTo(5f)
            close()
        }
    }.build()
}
