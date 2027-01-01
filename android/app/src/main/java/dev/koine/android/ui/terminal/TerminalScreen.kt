package dev.koine.android.ui.terminal

import android.annotation.SuppressLint
import android.content.Context
import android.net.http.SslError
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.SslErrorHandler
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import dev.koine.android.R
import dev.koine.android.data.launch.TerminalPage
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import kotlinx.coroutines.delay

/** What is left of the panel's page on this device: its cookie, its storage, its cache. */
object TerminalData {
    fun clear(context: Context) {
        // Never opened on this device: nothing to clear, and a WebView is slow to start.
        if (!File(context.dataDir, "app_webview").exists()) return
        runCatching {
            CookieManager.getInstance().run {
                removeAllCookies(null)
                flush()
            }
            WebStorage.getInstance().deleteAllData()
            WebView(context).run {
                clearCache(true)
                destroy()
            }
        }
    }
}

private enum class Stage { Loading, Shown, Failed }

/**
 * The panel's terminal of one session, over the whole screen. Only that: as soon as the page
 * leaves the terminal, this screen closes, and the rest of the panel is never seen.
 */
@Composable
fun TerminalScreen(
    url: String,
    cookie: String,
    onClose: () -> Unit,
    /** koined answered 401: the app checks its session, and shows its own sign-in. */
    onUnauthorized: () -> Unit,
    onOpenOutside: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val close by rememberUpdatedState(onClose)
    val unauthorized by rememberUpdatedState(onUnauthorized)
    val outside by rememberUpdatedState(onOpenOutside)
    var stage by remember(url) { mutableStateOf(Stage.Loading) }
    var attempt by remember(url) { mutableStateOf(0) }
    val context = LocalContext.current
    val web = remember(url, attempt) {
        runCatching {
            terminalView(
                context, url, cookie,
                onLeft = { close() },
                onUnauthorized = { unauthorized() },
                onOutside = { outside(it) },
                onFailed = { stage = Stage.Failed },
            )
        }.getOrNull()
    }
    BackHandler { close() }
    DisposableEffect(web) {
        onDispose {
            web?.stopLoading()
            web?.destroy()
        }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { web?.onResume() }
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { web?.onPause() }
    LaunchedEffect(web) {
        if (web == null) {
            stage = Stage.Failed
            return@LaunchedEffect
        }
        web.loadUrl(url)
        // The page is shown once the terminal covers it: never the panel behind.
        repeat(LOAD_CHECKS) {
            delay(LOAD_CHECK_MS)
            if (stage != Stage.Loading) return@LaunchedEffect
            web.evaluateJavascript(TerminalPage.IS_OPEN) { if (it == "true" && stage == Stage.Loading) stage = Stage.Shown }
        }
        if (stage == Stage.Loading) stage = Stage.Failed
    }

    val colors = KoineTheme.colors
    Box(modifier.fillMaxSize().background(colors.canvas).blockTaps().safeDrawingPadding().testTag("terminal_screen")) {
        if (web != null && stage != Stage.Failed) {
            AndroidView(factory = { web }, modifier = Modifier.fillMaxSize())
        }
        if (stage != Stage.Shown) {
            Box(Modifier.fillMaxSize().background(colors.canvas), contentAlignment = Alignment.Center) {
                if (stage == Stage.Loading) {
                    CircularProgressIndicator(Modifier.testTag("terminal_loading"))
                } else {
                    Column(
                        Modifier.padding(24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(stringResource(R.string.terminal_failed), style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center)
                        Button(onClick = {
                            stage = Stage.Loading
                            attempt++
                        }) { Text(stringResource(R.string.action_retry)) }
                        TextButton(onClick = { outside(url) }, modifier = Modifier.testTag("terminal_outside")) {
                            Text(stringResource(R.string.terminal_outside))
                        }
                        TextButton(onClick = { close() }) { Text(stringResource(R.string.action_back)) }
                    }
                }
            }
        }
    }
}

/** What is under this screen does not get its taps. It consumes none: that would cancel those of its own buttons. */
private fun Modifier.blockTaps(): Modifier = pointerInput(Unit) {}

private const val LOAD_CHECK_MS = 150L
private const val LOAD_CHECKS = 140

@SuppressLint("SetJavaScriptEnabled")
private fun terminalView(
    context: Context,
    url: String,
    cookie: String,
    onLeft: () -> Unit,
    onUnauthorized: () -> Unit,
    onOutside: (String) -> Unit,
    onFailed: () -> Unit,
): WebView = WebView(context).apply {
    // With no size of its own a WebView takes the page's, and the height of the screen is 0 in its styles.
    layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    settings.run {
        javaScriptEnabled = true
        // The panel keeps its text size there.
        domStorageEnabled = true
        allowFileAccess = false
        allowContentAccess = false
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        setGeolocationEnabled(false)
        setSupportMultipleWindows(false)
        javaScriptCanOpenWindowsAutomatically = false
        // The system's text size would break the rows of the terminal.
        textZoom = 100
    }
    CookieManager.getInstance().run {
        setAcceptCookie(true)
        setAcceptThirdPartyCookies(this@apply, false)
        setCookie(url, TerminalPage.cookie(cookie))
    }
    webChromeClient = object : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) = request.deny()
        override fun onGeolocationPermissionsShowPrompt(origin: String, callback: GeolocationPermissions.Callback) =
            callback.invoke(origin, false, false)
        // What the page writes to its console does not reach the device's log.
        override fun onConsoleMessage(message: android.webkit.ConsoleMessage) = true
    }
    webViewClient = object : WebViewClient() {
        private var asked = false

        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val to = request.url.toString()
            if (TerminalPage.sameOrigin(url, to)) return false
            if (request.isForMainFrame && request.url.scheme == "https") onOutside(to)
            return true
        }

        override fun doUpdateVisitedHistory(view: WebView, now: String, isReload: Boolean) {
            if (!TerminalPage.isTerminal(now)) onLeft()
        }

        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            onFailed()
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (request.isForMainFrame) onFailed()
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) {
            if (response.statusCode == 401 && !asked) {
                asked = true
                onUnauthorized()
            } else if (request.isForMainFrame) {
                onFailed()
            }
        }

        override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean {
            onFailed()
            return true
        }
    }
}
