package dev.koine.android.ui.components

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.koine.android.ui.theme.KoineTheme

/**
 * Known coding-agent clients that have a vector mark matching `clientIcons`
 * in `crates/koined/web/app.js`.
 */
enum class ClientIconKind(
    val canonicalKey: String,
    val displayName: String,
    val fillRuleEvenOdd: Boolean,
    val paths: List<String>,
) {
    Claude(
        canonicalKey = "claude",
        displayName = "Claude Code",
        fillRuleEvenOdd = true,
        paths = listOf(
            "M20.998 10.949H24v3.102h-3v3.028h-1.487V20H18v-2.921h-1.487V20H15v-2.921H9V20H7.488v-2.921H6V20H4.487v-2.921H3V14.05H0V10.95h3V5h17.998v5.949zM6 10.949h1.488V8.102H6v2.847zm10.51 0H18V8.102h-1.49v2.847z",
        ),
    ),
    Codex(
        canonicalKey = "codex",
        displayName = "Codex",
        fillRuleEvenOdd = false,
        paths = listOf(
            "M22.282 9.821a6 6 0 0 0-.516-4.91a6.05 6.05 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a6 6 0 0 0-3.998 2.9a6.05 6.05 0 0 0 .743 7.097a5.98 5.98 0 0 0 .51 4.911a6.05 6.05 0 0 0 6.515 2.9A6 6 0 0 0 13.26 24a6.06 6.06 0 0 0 5.772-4.206a6 6 0 0 0 3.997-2.9a6.06 6.06 0 0 0-.747-7.073M13.26 22.43a4.48 4.48 0 0 1-2.876-1.04l.141-.081l4.779-2.758a.8.8 0 0 0 .392-.681v-6.737l2.02 1.168a.07.07 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494M3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085l4.783 2.759a.77.77 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646M2.34 7.896a4.5 4.5 0 0 1 2.366-1.973V11.6a.77.77 0 0 0 .388.677l5.815 3.354l-2.02 1.168a.08.08 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.08.08 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667m2.01-3.023l-.141-.085l-4.774-2.782a.78.78 0 0 0-.785 0L9.409 9.23V6.897a.07.07 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.8.8 0 0 0-.393.681zm1.097-2.365l2.602-1.5l2.607 1.5v2.999l-2.597 1.5l-2.607-1.5Z",
        ),
    ),
    Antigravity(
        canonicalKey = "antigravity",
        displayName = "Antigravity",
        fillRuleEvenOdd = false,
        paths = listOf(
            "M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z",
        ),
    ),
    OpenCode(
        canonicalKey = "opencode",
        displayName = "OpenCode",
        fillRuleEvenOdd = true,
        paths = listOf(
            "M16 6H8v12h8V6zm4 16H4V2h16v20z",
        ),
    ),
    ZeroClaw(
        canonicalKey = "zeroclaw",
        displayName = "ZeroClaw",
        fillRuleEvenOdd = false,
        paths = listOf(
            "M4.5 19L9.8 5h2.4L6.9 19H4.5zm5.8 0L15.6 5H18l-5.3 14h-2.4zm5.8 0L21.4 5h-2.3l-5.3 14h2.3z",
        ),
    ),
    Generic(
        canonicalKey = "generic",
        displayName = "Generic MCP",
        fillRuleEvenOdd = true,
        paths = listOf(
            "M15.688 2.343 a2.588 2.588 0 0 0 -3.61 0 l-9.626 9.44 a.863 .863 0 0 1 -1.203 0 a.823 .823 0 0 1 0 -1.18 l9.626 -9.44 a4.313 4.313 0 0 1 6.016 0 a4.116 4.116 0 0 1 1.204 3.54 a4.3 4.3 0 0 1 3.609 1.18 l.05 .05 a4.115 4.115 0 0 1 0 5.9 l-8.706 8.537 a.274 .274 0 0 0 0 .393 l1.788 1.754 a.823 .823 0 0 1 0 1.18 a.863 .863 0 0 1 -1.203 0 l-1.788 -1.753 a1.92 1.92 0 0 1 0 -2.754 l8.706 -8.538 a2.47 2.47 0 0 0 0 -3.54 l-.05 -.049 a2.588 2.588 0 0 0 -3.607 -.003 l-7.172 7.034 l-.002 .002 l-.098 .097 a.863 .863 0 0 1 -1.204 0 a.823 .823 0 0 1 0 -1.18 l7.273 -7.133 a2.47 2.47 0 0 0 -.003 -3.537 z",
            "M14.485 4.703 a.823 .823 0 0 0 0 -1.18 a.863 .863 0 0 0 -1.204 0 l-7.119 6.982 a4.115 4.115 0 0 0 0 5.9 a4.314 4.314 0 0 0 6.016 0 l7.12 -6.982 a.823 .823 0 0 0 0 -1.18 a.863 .863 0 0 0 -1.204 0 l-7.119 6.982 a2.588 2.588 0 0 1 -3.61 0 a2.47 2.47 0 0 1 0 -3.54 l7.12 -6.982 z",
        ),
    ),
    ;

    val imageVector: ImageVector by lazy {
        val fillType = if (fillRuleEvenOdd) PathFillType.EvenOdd else PathFillType.NonZero
        ImageVector.Builder(
            name = "ClientIcon_$canonicalKey",
            defaultWidth = 24.dp,
            defaultHeight = 24.dp,
            viewportWidth = 24f,
            viewportHeight = 24f,
        ).apply {
            for (pathData in paths) {
                addPath(
                    pathData = addPathNodes(pathData),
                    pathFillType = fillType,
                    fill = SolidColor(Color.Black),
                )
            }
        }.build()
    }
}

private val ClaudeBrandColor = Color(0xFFD97757)
private val AntigravityBrandColor = Color(0xFF4285F4)

fun resolveClientIconKind(kind: String?): ClientIconKind? {
    val normalized = kind?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
    return when (normalized) {
        "claude" -> ClientIconKind.Claude
        "codex" -> ClientIconKind.Codex
        "antigravity" -> ClientIconKind.Antigravity
        "opencode" -> ClientIconKind.OpenCode
        "zeroclaw" -> ClientIconKind.ZeroClaw
        "generic" -> ClientIconKind.Generic
        else -> null
    }
}

/**
 * Renders the vector icon for a known agent client (18 dp scaled with system font size,
 * no background), or falls back to the text badge when the client has no known icon.
 */
@Composable
fun ClientIcon(
    kind: String?,
    modifier: Modifier = Modifier,
    fallbackTagStyle: TextStyle = MaterialTheme.typography.labelSmall,
) {
    val trimmed = kind?.trim()?.takeIf { it.isNotEmpty() } ?: return
    val iconKind = resolveClientIconKind(trimmed)
    val colors = KoineTheme.colors

    if (iconKind != null) {
        val tint = when (iconKind) {
            ClientIconKind.Claude -> ClaudeBrandColor
            ClientIconKind.Antigravity -> AntigravityBrandColor
            ClientIconKind.Codex,
            ClientIconKind.OpenCode,
            ClientIconKind.ZeroClaw,
            -> MaterialTheme.colorScheme.onSurface
            ClientIconKind.Generic -> colors.mutedForeground
        }
        val scaledSize = with(LocalDensity.current) { 18.sp.toDp() }
        Icon(
            imageVector = iconKind.imageVector,
            contentDescription = iconKind.displayName,
            tint = tint,
            modifier = modifier.size(scaledSize),
        )
    } else {
        Surface(
            modifier = modifier,
            shape = RoundedCornerShape(6.dp),
            color = colors.brandSoft,
        ) {
            Text(
                text = trimmed,
                style = fallbackTagStyle,
                color = colors.brandInk,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            )
        }
    }
}
