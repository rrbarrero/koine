package dev.koine.android.ui.agents

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.MainTab
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class AgentsScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val cards = mapOf(
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos-x8664",
            cwd = "/home/dev/devel/rust/koine",
            alias = "bloom",
            version = "0.24.7",
            online = true,
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            cwd = "/home/dev/koine",
            alias = "wisp",
            version = "0.24.7",
            online = true,
        ),
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            cwd = "/Users/dev/devel/koine",
            alias = "reef",
            version = "0.24.7",
            online = false,
        ),
        "default:cachyos-launcher" to AgentCard(
            id = "cachyos-launcher",
            namespace = "default",
            kind = "launcher",
            host = "cachyos-x8664",
            alias = "lime",
            online = true,
        ),
    )

    private val adminAgents = listOf(
        AdminAgentRecord(
            id = "default:vps-legacy",
            namespace = "default",
            agentId = "vps-legacy",
            enabled = true,
            machine = "vps-ovh",
        ),
    )

    private val hostLabels = mapOf(
        "cachyos-x8664" to "Workstation",
        "ser5" to "Home Server",
        "macbook" to "MacBook Air",
    )

    private val approvals = listOf(
        ApprovalItem(
            id = "apr-1",
            agent = "default:cachyos-codex",
            tool = "Bash",
            summary = "cargo test",
            cwd = "/home/dev/devel/rust/koine",
            expiresAt = Instant.now().plusSeconds(90).toString(),
        ),
    )

    @Test
    fun capture01AgentsLight() {
        renderAgents(dark = false, filename = "agents_01_light.png")
    }

    @Test
    fun capture02AgentsDark() {
        renderAgents(dark = true, filename = "agents_02_dark.png")
    }

    private fun renderAgents(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Agents,
                        approvals = approvals,
                        cards = cards,
                        hostLabels = hostLabels,
                        adminAgents = adminAgents,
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
