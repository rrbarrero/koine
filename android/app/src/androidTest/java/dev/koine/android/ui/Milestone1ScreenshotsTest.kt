package dev.koine.android.ui

import android.graphics.Bitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.login.LoginScreen
import dev.koine.android.ui.login.LoginUiState
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant

class Milestone1ScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private fun sampleApprovals(): List<ApprovalItem> = listOf(
        ApprovalItem(
            id = "apr-1",
            agent = "default:cachyos-codex-koine",
            conversation = "conv-1",
            tool = "Bash",
            summary = "cargo test --locked -p koined -- api_approvals",
            truncated = false,
            cwd = "/home/dev/devel/rust/koine",
            expiresAt = Instant.now().plusSeconds(105).toString(),
        ),
        ApprovalItem(
            id = "apr-2",
            agent = "default:ser5-opencode-koine",
            conversation = "conv-2",
            tool = "Bash",
            summary = "git diff --stat && systemctl --user status koine-bridge …",
            truncated = true,
            cwd = "/home/dev/koine",
            expiresAt = Instant.now().plusSeconds(38).toString(),
        ),
    )

    private fun sampleCards(): Map<String, AgentCard> = mapOf(
        "default:cachyos-codex-koine" to AgentCard(
            id = "cachyos-codex-koine",
            namespace = "default",
            kind = "codex",
            host = "cachyos-x8664",
            alias = "bloom",
            online = true,
        ),
        "default:ser5-opencode-koine" to AgentCard(
            id = "ser5-opencode-koine",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            alias = "wisp",
            online = true,
        ),
    )

    private fun sampleHostLabels(): Map<String, String> = mapOf(
        "cachyos-x8664" to "Workstation",
        "ser5" to "Home Server",
    )

    @Test
    fun captureLoginLight() {
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                LoginScreen(
                    state = LoginUiState(
                        serverUrl = "https://bus.example.com",
                        username = "admin",
                        password = "sample-password",
                    ),
                    onServerUrlChange = {},
                    onUsernameChange = {},
                    onPasswordChange = {},
                    onTotpCodeChange = {},
                    onSubmitCredentials = {},
                    onSubmitTotp = {},
                    onBackToCredentials = {},
                )
            }
        }
        composeRule.waitForIdle()
        saveScreenshot("01_login_light.png")
    }

    @Test
    fun captureLoginDark() {
        composeRule.setContent {
            KoineTheme(darkTheme = true) {
                LoginScreen(
                    state = LoginUiState(
                        serverUrl = "https://bus.example.com",
                        username = "admin",
                        password = "sample-password",
                    ),
                    onServerUrlChange = {},
                    onUsernameChange = {},
                    onPasswordChange = {},
                    onTotpCodeChange = {},
                    onSubmitCredentials = {},
                    onSubmitTotp = {},
                    onBackToCredentials = {},
                )
            }
        }
        composeRule.waitForIdle()
        saveScreenshot("02_login_dark.png")
    }

    @Test
    fun captureApprovalsLight() {
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                MainShell(
                    username = "admin",
                    connectionIndicator = ConnectionIndicator.Live,
                    selectedTab = MainTab.Approvals,
                    approvals = sampleApprovals(),
                    cards = sampleCards(),
                    hostLabels = sampleHostLabels(),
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
            }
        }
        composeRule.waitForIdle()
        saveScreenshot("03_approvals_light.png")
    }

    @Test
    fun captureApprovalsDark() {
        composeRule.setContent {
            KoineTheme(darkTheme = true) {
                MainShell(
                    username = "admin",
                    connectionIndicator = ConnectionIndicator.Live,
                    selectedTab = MainTab.Approvals,
                    approvals = sampleApprovals(),
                    cards = sampleCards(),
                    hostLabels = sampleHostLabels(),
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
            }
        }
        composeRule.waitForIdle()
        saveScreenshot("04_approvals_dark.png")
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val bitmap = composeRule.onRoot().captureToImage().asAndroidBitmap()
        val dir = instrumentation.targetContext.getExternalFilesDir("screenshots")
            ?: instrumentation.targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }
}
