package dev.koine.android.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.login.LoginScreen
import dev.koine.android.ui.login.LoginUiState
import dev.koine.android.ui.login.LoginUiStep
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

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
    fun capture01LoginLight() {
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
        saveScreenshot("01_login_light.png")
    }

    @Test
    fun capture02LoginDark() {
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
        saveScreenshot("02_login_dark.png")
    }

    @Test
    fun capture03ApprovalsLight() {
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
        saveScreenshot("03_approvals_light.png")
    }

    @Test
    fun capture04ApprovalsDark() {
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
        saveScreenshot("04_approvals_dark.png")
    }

    @Test
    fun capture05TotpLight() {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = false) {
                    LoginScreen(
                        state = LoginUiState(
                            step = LoginUiStep.Totp,
                            serverUrl = "https://bus.example.com",
                            username = "admin",
                            totpCode = "482910",
                            ticket = "tkt-demo",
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
        }
        saveScreenshot("05_totp_light_es.png")
    }

    @Test
    fun capture06ApprovalsEmptyLight() {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = false) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Approvals,
                        approvals = emptyList(),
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
        }
        saveScreenshot("06_approvals_empty_light_es.png")
    }

    @Test
    fun capture07DenyDialogDark() {
        val openCodePair = listOf(
            ApprovalItem(
                id = "apr-oc-1",
                agent = "default:ser5-opencode-koine",
                conversation = "conv-shared",
                tool = "Bash",
                summary = "rm -rf target/tmp && cargo check",
                truncated = false,
                cwd = "/home/dev/koine",
                expiresAt = Instant.now().plusSeconds(85).toString(),
            ),
            ApprovalItem(
                id = "apr-oc-2",
                agent = "default:ser5-opencode-koine",
                conversation = "conv-shared",
                tool = "Bash",
                summary = "cargo test",
                truncated = false,
                cwd = "/home/dev/koine",
                expiresAt = Instant.now().plusSeconds(90).toString(),
            ),
        )
        composeRule.setContent {
            KoineTheme(darkTheme = true) {
                MainShell(
                    username = "admin",
                    connectionIndicator = ConnectionIndicator.Live,
                    selectedTab = MainTab.Approvals,
                    approvals = openCodePair,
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
        composeRule.onNodeWithTag("deny_btn_apr-oc-1").performClick()
        saveScreenshot("07_deny_dialog_dark.png")
    }

    @Test
    fun capture08TruncatedCardEs() {
        val truncatedOnly = listOf(sampleApprovals()[1])
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = false) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Approvals,
                        approvals = truncatedOnly,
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
        }
        saveScreenshot("08_truncated_card_light_es.png")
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
        Thread.sleep(900)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var bitmap = instrumentation.uiAutomation.takeScreenshot()
        // If SurfaceFlinger hasn't composited the first frame yet, retry once.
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
