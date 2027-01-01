package dev.koine.android.ui.components

import androidx.compose.material3.SwitchColors
import androidx.compose.material3.SwitchDefaults
import androidx.compose.runtime.Composable
import dev.koine.android.ui.theme.KoineTheme

/** Off, the theme's outline is too pale to be seen: it looked disabled. */
@Composable
fun koineSwitchColors(): SwitchColors = SwitchDefaults.colors(
    uncheckedThumbColor = KoineTheme.colors.mutedForeground,
    uncheckedBorderColor = KoineTheme.colors.mutedForeground,
    uncheckedTrackColor = KoineTheme.colors.card,
)
