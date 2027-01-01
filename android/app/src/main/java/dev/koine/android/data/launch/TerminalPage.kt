package dev.koine.android.data.launch

import java.net.URI

/** The panel's terminal page, as the app opens it. */
object TerminalPage {
    /** The terminal fills the page, also where the panel would show it as a window over itself. */
    private const val WHOLE =
        "#terminal-dialog>.term{inset:0!important;translate:none!important;width:100%!important;" +
            "height:100dvh!important;border-radius:0!important}" +
            "#terminal-dialog::backdrop{background:Canvas!important;opacity:1!important}" +
            // A phone on its side with its keyboard open: the last lines and the keys, before the title.
            "@media (max-height:13rem){#terminal-dialog .term-head{display:none!important}" +
            "#terminal-dialog .term-controls{gap:2px!important;padding-block:2px!important}" +
            "#terminal-dialog :is(.term-key,.term-send,.term-write){height:1.75rem!important}" +
            "#terminal-dialog .term-input{min-height:1.75rem!important;max-height:1.75rem!important;padding-block:1px!important}}"

    /** Whether the page shows its terminal now, and it alone. */
    const val IS_OPEN = "(() => {" +
        "if (!document.getElementById('terminal-dialog')?.open) return false;" +
        "if (!window.koineApp) {" +
        "window.koineApp = new CSSStyleSheet(); window.koineApp.replaceSync('$WHOLE');" +
        "document.adoptedStyleSheets = [...document.adoptedStyleSheets, window.koineApp];" +
        "} return true; })()"

    /** koined's own cookie, with the attributes it gives it. */
    fun cookie(session: String): String = "koine_session=$session; Path=/; Secure; HttpOnly; SameSite=Strict"

    fun isTerminal(url: String): Boolean = url.substringAfter('#', "").startsWith("/terminal/")

    fun sameOrigin(one: String, other: String): Boolean = origin(one)?.let { it == origin(other) } == true

    private fun origin(url: String): Triple<String, String, Int>? = runCatching {
        // What follows the # may not be a valid URI, and says nothing of the origin.
        val uri = URI(url.substringBefore('#').substringBefore('?'))
        val scheme = uri.scheme.lowercase()
        if (scheme != "https" || uri.userInfo != null) return null
        Triple(scheme, uri.host.lowercase(), if (uri.port == -1) 443 else uri.port)
    }.getOrNull()
}
