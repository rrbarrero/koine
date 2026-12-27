package dev.koine.android.ui.theme

import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat

@Immutable
data class KoineExtendedColors(
    val canvas: Color,
    val card: Color,
    val cardSubtle: Color,
    val border: Color,
    val inputBorder: Color,
    val mutedForeground: Color,
    val brand: Color,
    val brandSoft: Color,
    val brandInk: Color,
    val online: Color,
    val onlineSoft: Color,
    val onlineInk: Color,
    val amber: Color,
    val amberSoft: Color,
    val amberBorder: Color,
    val amberInk: Color,
    val danger: Color,
    val dangerSoft: Color,
    val dangerBorder: Color,
    val dangerInk: Color,
    val codeBackground: Color,
    val codeForeground: Color,
)

private val LightExtendedColors = KoineExtendedColors(
    canvas = Color(0xFFE9EDF7),
    card = Color(0xFFFFFFFF),
    cardSubtle = Color(0xFFF5F7FC),
    border = Color(0xFFE3E7F0),
    inputBorder = Color(0xFFD5DBE8),
    mutedForeground = Color(0xFF56607A),
    brand = Color(0xFF2F5BEA),
    brandSoft = Color(0xFFDDE6FF),
    brandInk = Color(0xFF2F5BEA),
    online = Color(0xFF16936A),
    onlineSoft = Color(0xFFDFF5EC),
    onlineInk = Color(0xFF0E684B),
    amber = Color(0xFFF59E0B),
    amberSoft = Color(0xFFFEF3C7),
    amberBorder = Color(0xFFFCD34D),
    amberInk = Color(0xFF78350F),
    danger = Color(0xFFDC2626),
    dangerSoft = Color(0xFFFEE2E2),
    dangerBorder = Color(0xFFFCA5A5),
    dangerInk = Color(0xFF991B1B),
    codeBackground = Color(0xFFF1F4FA),
    codeForeground = Color(0xFF172033),
)

private val DarkExtendedColors = KoineExtendedColors(
    canvas = Color(0xFF0B0F19),
    card = Color(0xFF151B2A),
    cardSubtle = Color(0xFF1B2233),
    border = Color(0xFF232B3D),
    inputBorder = Color(0xFF2F3A52),
    mutedForeground = Color(0xFF98A1B8),
    brand = Color(0xFF3D6BFF),
    brandSoft = Color(0xFF22305A),
    brandInk = Color(0xFF9DB4FF),
    online = Color(0xFF34C38A),
    onlineSoft = Color(0xFF12362B),
    onlineInk = Color(0xFF8EEAC3),
    amber = Color(0xFFFBBF24),
    amberSoft = Color(0xFF32240B),
    amberBorder = Color(0xFF785113),
    amberInk = Color(0xFFFDE68A),
    danger = Color(0xFFF87171),
    dangerSoft = Color(0xFF38171C),
    dangerBorder = Color(0xFF7F2931),
    dangerInk = Color(0xFFFECACA),
    codeBackground = Color(0xFF0F1420),
    codeForeground = Color(0xFFE6E9F2),
)

private val KoineLightColorScheme = lightColorScheme(
    primary = Color(0xFF2F5BEA),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFDDE6FF),
    onPrimaryContainer = Color(0xFF19358F),
    secondary = Color(0xFFEEF1F8),
    onSecondary = Color(0xFF26324D),
    secondaryContainer = Color(0xFFE4E9F6),
    onSecondaryContainer = Color(0xFF172033),
    tertiary = Color(0xFF16936A),
    onTertiary = Color(0xFFFFFFFF),
    background = Color(0xFFE9EDF7),
    onBackground = Color(0xFF172033),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF172033),
    surfaceVariant = Color(0xFFF1F3F9),
    onSurfaceVariant = Color(0xFF56607A),
    outline = Color(0xFFD5DBE8),
    outlineVariant = Color(0xFFE3E7F0),
    error = Color(0xFFDC2626),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFEE2E2),
    onErrorContainer = Color(0xFF991B1B),
)

private val KoineDarkColorScheme = darkColorScheme(
    primary = Color(0xFF3D6BFF),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFF22305A),
    onPrimaryContainer = Color(0xFF9DB4FF),
    secondary = Color(0xFF1F2738),
    onSecondary = Color(0xFFCBD3E4),
    secondaryContainer = Color(0xFF253047),
    onSecondaryContainer = Color(0xFFE6E9F2),
    tertiary = Color(0xFF34C38A),
    onTertiary = Color(0xFF062519),
    background = Color(0xFF0B0F19),
    onBackground = Color(0xFFE6E9F2),
    surface = Color(0xFF151B2A),
    onSurface = Color(0xFFE6E9F2),
    surfaceVariant = Color(0xFF1F2738),
    onSurfaceVariant = Color(0xFF98A1B8),
    outline = Color(0xFF2A3348),
    outlineVariant = Color(0xFF232B3D),
    error = Color(0xFFF87171),
    onError = Color(0xFF450A0A),
    errorContainer = Color(0xFF38171C),
    onErrorContainer = Color(0xFFFECACA),
)

val LocalKoineColors = staticCompositionLocalOf { LightExtendedColors }

object KoineTheme {
    val colors: KoineExtendedColors
        @Composable get() = LocalKoineColors.current
}

@Composable
fun KoineTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val extendedColors = if (darkTheme) DarkExtendedColors else LightExtendedColors
    val materialColors = if (darkTheme) KoineDarkColorScheme else KoineLightColorScheme

    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            val insetsController = WindowCompat.getInsetsController(window, view)
            insetsController.isAppearanceLightStatusBars = !darkTheme
            insetsController.isAppearanceLightNavigationBars = !darkTheme
        }
    }

    CompositionLocalProvider(LocalKoineColors provides extendedColors) {
        MaterialTheme(
            colorScheme = materialColors,
            typography = KoineTypography,
            content = content,
        )
    }
}
