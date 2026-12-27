package dev.koine.android.ui.devices

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.DeviceRecord
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.MainTab
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.util.Locale

class Phase2ScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val sampleDevices = listOf(
        DeviceRecord(
            id = "dev-1",
            name = "Pixel 9 Pro",
            username = "admin",
            createdAt = "2026-12-27T18:00:00Z",
            lastUsedAt = "2026-12-27T19:30:00Z",
            push = true,
            current = true,
        ),
        DeviceRecord(
            id = "dev-2",
            name = "Pixel Tablet",
            username = "admin",
            createdAt = "2026-12-20T10:00:00Z",
            lastUsedAt = "2026-12-26T22:15:00Z",
            push = false,
            current = false,
        ),
    )

    @Test
    fun capture01BiometricOfferLight() {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = false) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Approvals,
                        approvals = emptyList(),
                        cards = emptyMap(),
                        hostLabels = emptyMap(),
                        isLoadingApprovals = false,
                        decidingIds = emptySet(),
                        errorMessage = null,
                        onSelectTab = {},
                        onRefreshApprovals = {},
                        onApprove = {},
                        onDeny = { _, _ -> },
                        onDismissError = {},
                        onLogout = {},
                    )
                    BiometricEnrollmentOfferDialog(
                        defaultDeviceName = "Pixel 9 Pro",
                        onEnable = {},
                        onSkip = {},
                    )
                }
            }
        }
        saveScreenshot("p2_01_biometric_offer_light.png")
    }

    @Test
    fun capture02DevicesLight() {
        renderDevices(dark = false, filename = "p2_02_devices_light.png")
    }

    @Test
    fun capture03DevicesDark() {
        renderDevices(dark = true, filename = "p2_03_devices_dark.png")
    }

    private fun renderDevices(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    DevicesScreen(
                        devices = sampleDevices,
                        pushAvailable = true,
                        isLoading = false,
                        revokingIds = emptySet(),
                        onBack = {},
                        onRefresh = {},
                        onRevoke = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    @Composable
    private fun WithLocale(languageTag: String, content: @Composable () -> Unit) {
        val baseContext = LocalContext.current
        val locale = Locale.forLanguageTag(languageTag)
        val config = Configuration(baseContext.resources.configuration).apply {
            setLocale(locale)
        }
        val localizedContext = baseContext.createConfigurationContext(config)
        CompositionLocalProvider(
            LocalContext provides localizedContext,
            LocalConfiguration provides config,
            content = content,
        )
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        Thread.sleep(800)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var bitmap = instrumentation.uiAutomation.takeScreenshot()
        if (bitmap == null || isMostlyBlank(bitmap)) {
            bitmap?.recycle()
            Thread.sleep(900)
            bitmap = instrumentation.uiAutomation.takeScreenshot()
        }
        bitmap ?: return
        val dir = instrumentation.targetContext.getExternalFilesDir("screenshots")
            ?: instrumentation.targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }

    private fun isMostlyBlank(bitmap: Bitmap): Boolean {
        val sample = bitmap.getPixel(bitmap.width / 2, bitmap.height / 2)
        val topLeft = bitmap.getPixel(bitmap.width / 4, bitmap.height / 4)
        val bottomRight = bitmap.getPixel((bitmap.width * 3) / 4, (bitmap.height * 3) / 4)
        return sample == topLeft && sample == bottomRight && sample == android.graphics.Color.WHITE
    }
}
