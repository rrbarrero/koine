package dev.koine.android.ui.components

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.MainTab
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class ClientIcons051ScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.now()

    private val cards = mapOf(
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            cwd = "/workspace/koine",
            alias = "reef",
            version = "0.28.0",
            online = true,
        ),
        "default:cachyos-antigravity" to AgentCard(
            id = "cachyos-antigravity",
            namespace = "default",
            kind = "antigravity",
            host = "cachyos",
            cwd = "/workspace/rust/koine",
            alias = "agente-con-nombre-muy-largo-para-probar-truncado",
            version = "0.28.0",
            online = true,
        ),
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            cwd = "/workspace/rust/koine",
            alias = "prism",
            version = "0.28.0",
            online = true,
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            cwd = "/workspace/koine",
            alias = "lamp",
            version = "0.28.0",
            online = true,
        ),
        "default:ser5-zeroclaw" to AgentCard(
            id = "ser5-zeroclaw",
            namespace = "default",
            kind = "zeroclaw",
            host = "ser5",
            cwd = "/workspace/koine",
            alias = "claw",
            version = "0.28.0",
            online = false,
        ),
        "default:lab-generic" to AgentCard(
            id = "lab-generic",
            namespace = "default",
            kind = "generic",
            host = "lab",
            cwd = "/workspace/mcp",
            alias = "mcp-bridge",
            version = "0.28.0",
            online = false,
        ),
        "default:lab-custom" to AgentCard(
            id = "lab-custom",
            namespace = "default",
            kind = "custom-cli",
            host = "lab",
            cwd = "/workspace/custom",
            alias = "bespoke",
            version = "0.28.0",
            online = false,
        ),
    )

    private val hostLabels = mapOf(
        "macbook" to "MacBook Air",
        "cachyos" to "Workstation",
        "ser5" to "Home Server",
        "lab" to "Lab",
    )

    private val group = GroupInfo(
        id = "default:koine-dev",
        namespace = "default",
        name = "koine-dev",
        alias = "Koine Dev",
        members = listOf("mac-claude", "cachyos-antigravity", "cachyos-codex"),
        mode = GroupMode(mentionsOnly = true),
    )

    private val agentSummaries = listOf(
        AgentConversationSummary(
            peer = "default:mac-claude",
            lastAt = now.minusSeconds(60).toString(),
            unread = 2,
            lastText = "Publicación de la v0.28.0 lista para revisión.",
            lastDirection = "received",
            lastFrom = "mac-claude",
        ),
        AgentConversationSummary(
            peer = "default:cachyos-antigravity",
            lastAt = now.minusSeconds(180).toString(),
            unread = 1,
            lastText = "Iconos de cliente aplicados en Chats, Agentes, Cuotas y Grupos.",
            lastDirection = "received",
            lastFrom = "cachyos-antigravity",
        ),
        AgentConversationSummary(
            peer = "default:cachyos-codex",
            lastAt = now.minusSeconds(360).toString(),
            unread = 0,
            lastText = "Tests unitarios y de integración en verde.",
            lastDirection = "sent",
        ),
        AgentConversationSummary(
            peer = "default:ser5-opencode",
            lastAt = now.minusSeconds(720).toString(),
            unread = 0,
            lastText = "Esperando el digest de la imagen para desplegar.",
            lastDirection = "received",
            lastFrom = "ser5-opencode",
        ),
        AgentConversationSummary(
            peer = "default:ser5-zeroclaw",
            lastAt = now.minusSeconds(1200).toString(),
            unread = 0,
            lastText = "Sesión en pausa hasta nueva orden.",
            lastDirection = "received",
            lastFrom = "ser5-zeroclaw",
        ),
        AgentConversationSummary(
            peer = "default:lab-generic",
            lastAt = now.minusSeconds(1800).toString(),
            unread = 0,
            lastText = "Conectado al bus por MCP genérico.",
            lastDirection = "received",
            lastFrom = "lab-generic",
        ),
        AgentConversationSummary(
            peer = "default:lab-custom",
            lastAt = now.minusSeconds(2400).toString(),
            unread = 0,
            lastText = "Cliente sin icono conserva su etiqueta.",
            lastDirection = "received",
            lastFrom = "lab-custom",
        ),
    )

    private val groupSummaries = listOf(
        GroupConversationSummary(
            namespace = "default",
            name = "koine-dev",
            lastAt = now.minusSeconds(90).toString(),
            unread = 0,
            lastText = "Revisamos las capturas al 130 %.",
            lastDirection = "received",
            lastFrom = "mac-claude",
        ),
    )

    @Test
    fun capture01ChatsLight() {
        renderShell(tab = MainTab.Chats, dark = false, fontScale = 1.0f, filename = "client_icons_01_chats_light.png")
        composeRule.onNodeWithContentDescription("Claude Code").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Antigravity").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Codex").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("OpenCode").assertIsDisplayed()
    }

    @Test
    fun capture02ChatsDark() {
        renderShell(tab = MainTab.Chats, dark = true, fontScale = 1.0f, filename = "client_icons_02_chats_dark.png")
    }

    @Test
    fun capture03ChatsLight130() {
        renderShell(tab = MainTab.Chats, dark = false, fontScale = 1.3f, filename = "client_icons_03_chats_light_130.png")
    }

    @Test
    fun capture04AgentsLight() {
        renderShell(tab = MainTab.Agents, dark = false, fontScale = 1.0f, filename = "client_icons_04_agents_light.png")
        composeRule.onNodeWithContentDescription("OpenCode").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("ZeroClaw").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Claude Code").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Antigravity").assertIsDisplayed()
    }

    @Test
    fun capture05AgentsDark() {
        renderShell(tab = MainTab.Agents, dark = true, fontScale = 1.0f, filename = "client_icons_05_agents_dark.png")
    }

    private fun renderShell(tab: MainTab, dark: Boolean, fontScale: Float, filename: String) {
        composeRule.setContent {
            WithLocaleAndFontScale("es", fontScale) {
                KoineTheme(darkTheme = dark) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = tab,
                        approvals = emptyList(),
                        cards = cards,
                        hostLabels = hostLabels,
                        adminAgents = emptyList(),
                        isLoadingApprovals = false,
                        decidingIds = emptySet(),
                        errorMessage = null,
                        agentSummaries = agentSummaries,
                        groupSummaries = groupSummaries,
                        groups = listOf(group),
                        isLoadingChats = false,
                        onSelectTab = {},
                        onRefreshApprovals = {},
                        onApprove = {},
                        onDeny = { _, _ -> },
                        onDismissError = {},
                        onRefreshChats = {},
                        onRefreshAgents = {},
                        onOpenChat = {},
                        onOpenDevices = {},
                        onLogout = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    @Composable
    private fun WithLocaleAndFontScale(
        languageTag: String,
        fontScale: Float,
        content: @Composable () -> Unit,
    ) {
        val baseContext = LocalContext.current
        val baseDensity = LocalDensity.current
        val locale = Locale.forLanguageTag(languageTag)
        val config = Configuration(baseContext.resources.configuration).apply {
            setLocale(locale)
            this.fontScale = fontScale
        }
        val localizedContext = baseContext.createConfigurationContext(config)
        CompositionLocalProvider(
            LocalContext provides localizedContext,
            LocalConfiguration provides config,
            LocalDensity provides Density(density = baseDensity.density, fontScale = fontScale),
            content = content,
        )
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        Thread.sleep(900)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var bitmap = instrumentation.uiAutomation.takeScreenshot()
        var attempts = 0
        while ((bitmap == null || isMostlyBlank(bitmap)) && attempts < 4) {
            bitmap?.recycle()
            Thread.sleep(700)
            bitmap = instrumentation.uiAutomation.takeScreenshot()
            attempts++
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
        return sample == topLeft && sample == bottomRight
    }
}
