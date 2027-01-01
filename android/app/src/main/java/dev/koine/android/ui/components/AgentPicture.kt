package dev.koine.android.ui.components

import android.graphics.Paint
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.koine.android.data.pictures.PictureLogic
import dev.koine.android.data.pictures.Pictures

/** An older koined has none: then every agent gets its pattern. */
val LocalPictures = staticCompositionLocalOf { Pictures() }

private val glyphs = Paint()

/** Whether this phone can draw it. */
fun canDraw(emoji: String): Boolean = glyphs.hasGlyph(emoji)

/** An agent's picture: an emoji, or a pattern of its own. Its name is always beside it. */
@Composable
fun AgentPicture(identity: String, name: String, size: Dp, modifier: Modifier = Modifier) {
    val pictures = LocalPictures.current
    val emoji = remember(pictures, identity, name) { PictureLogic.emoji(pictures, identity, name)?.takeIf(::canDraw) }
    val hue = remember(identity) { PictureLogic.hue(identity) }
    Box(
        modifier
            .size(size)
            .clip(RoundedCornerShape(size * 0.32f))
            .background(if (emoji != null) Color.hsl(hue, 0.35f, 0.30f) else Color.hsl(hue, 0.45f, 0.24f))
            .clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        if (emoji != null) {
            // It fills its box whatever the size of the text.
            Text(emoji, fontSize = with(LocalDensity.current) { (size * 0.52f).toSp() }, maxLines = 1, softWrap = false)
        } else {
            val squares = remember(identity) { PictureLogic.squares(identity) }
            Canvas(Modifier.fillMaxSize()) {
                val cell = this.size.width / 7
                for ((column, row) in squares) {
                    // A little over, so that no line shows between two.
                    drawRect(Color.hsl(hue, 0.80f, 0.68f), Offset((column + 1) * cell, (row + 1) * cell), Size(cell + 0.5f, cell + 0.5f))
                }
            }
        }
    }
}
