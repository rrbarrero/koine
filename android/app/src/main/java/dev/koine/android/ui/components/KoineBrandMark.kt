package dev.koine.android.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.koine.android.ui.theme.KoineTheme

enum class ConnectionIndicator {
    Live,
    Reconnecting,
    Offline,
}

/**
 * Koine emblem derived from crates/koined/web/favicon.svg, with an optional
 * live-feed status dot matching the web panel rail badge.
 */
@Composable
fun KoineBrandMark(
    modifier: Modifier = Modifier,
    size: Dp = 44.dp,
    connectionIndicator: ConnectionIndicator? = null,
) {
    val colors = KoineTheme.colors
    val corner = size * 0.27f

    Box(modifier = modifier.size(size)) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .clip(RoundedCornerShape(corner))
                .background(Color(0xFFEA580C)),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(modifier = Modifier.matchParentSize()) {
                val scale = this.size.minDimension / 32f
                val stroke = 3.4f * scale
                val cream = Color(0xFFFFF7ED)
                val peach = Color(0xFFFDBA74)

                drawLine(
                    color = cream,
                    start = Offset(10.5f * scale, 7.5f * scale),
                    end = Offset(10.5f * scale, 24.5f * scale),
                    strokeWidth = stroke,
                    cap = StrokeCap.Round,
                )
                drawLine(
                    color = cream,
                    start = Offset(11.0f * scale, 19.5f * scale),
                    end = Offset(19.5f * scale, 12.5f * scale),
                    strokeWidth = stroke,
                    cap = StrokeCap.Round,
                )
                drawLine(
                    color = cream,
                    start = Offset(14.5f * scale, 17.0f * scale),
                    end = Offset(19.5f * scale, 23.5f * scale),
                    strokeWidth = stroke,
                    cap = StrokeCap.Round,
                )
                drawCircle(
                    color = cream,
                    radius = 3.2f * scale,
                    center = Offset(21.5f * scale, 11.0f * scale),
                )
                drawCircle(
                    color = peach,
                    radius = 3.2f * scale,
                    center = Offset(21.5f * scale, 24.0f * scale),
                )
            }
        }

        if (connectionIndicator != null) {
            val dotColor = when (connectionIndicator) {
                ConnectionIndicator.Live -> colors.online
                ConnectionIndicator.Reconnecting -> colors.amber
                ConnectionIndicator.Offline -> colors.mutedForeground
            }
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .size(13.dp)
                    .clip(CircleShape)
                    .background(dotColor)
                    .border(2.5.dp, colors.canvas, CircleShape),
            )
        }
    }
}
