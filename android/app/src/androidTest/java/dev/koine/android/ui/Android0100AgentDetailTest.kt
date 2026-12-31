package dev.koine.android.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.launch.AgentTerminalMatch
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentQuota
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.model.QuotaWindow
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.ui.chats.AgentDetailSheet
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.FixMethodOrder
import org.junit.Rule
import org.junit.Test
import org.junit.runners.MethodSorters
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

/**
 * Instrumented UI tests and light/dark screenshots for Android 0.10.0 Agent Detail Sheet.
 * All fixture data is invented.
 */
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
class Android0100AgentDetailTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.parse("2026-12-31T10:00:00Z")
    private val nowMs = now.toEpochMilli()

    private val hostLabels = mapOf("devbox-1" to "Devbox Alpha")

    private val sampleGroups = listOf(
        GroupInfo(
            id = "acme:billing-api",
            namespace = "acme",
            name = "billing-api",
            alias = "Billing API",
            members = listOf("dev-atlas", "dev-nova"),
        ),
        GroupInfo(
            id = "acme:release-ops",
            namespace = "acme",
            name = "release-ops",
            alias = "Release Ops",
            members = listOf("dev-atlas"),
        ),
    )

    private val sampleRole = RoleRecord(
        agent = "acme:dev-atlas",
        role = "Maintains billing migrations, invoice jobs, and API contract tests.",
    )

    private val atlasWithConsole = AgentCard(
        id = "dev-atlas",
        namespace = "acme",
        kind = "claude",
        host = "devbox-1",
        cwd = "/workspace/acme/services/billing-api",
        alias = "Atlas",
        version = "0.28.0",
        online = true,
        since = now.minusSeconds(3600).toString(),
        quota = AgentQuota(
            source = "claude",
            plan = "Max",
            measuredAt = now.minusSeconds(90).toString(),
            windows = listOf(
                QuotaWindow(
                    id = "opus_5h",
                    label = "Opus 5h",
                    remaining = 0.72,
                    resetsAt = now.plusSeconds(7200).toString(),
                ),
                QuotaWindow(
                    id = "opus_7d",
                    label = "Opus 7d",
                    remaining = 0.85,
                    resetsAt = now.plusSeconds(86400 * 4).toString(),
                ),
            ),
        ),
    )

    private val atlasPaused = atlasWithConsole.copy(
        quota = AgentQuota(
            source = "claude",
            plan = "Max",
            measuredAt = now.minusSeconds(60).toString(),
            windows = listOf(
                QuotaWindow(
                    id = "opus_5h",
                    label = "Opus 5h",
                    remaining = 0.05,
                    resetsAt = now.plusSeconds(2700).toString(),
                ),
                QuotaWindow(
                    id = "opus_7d",
                    label = "Opus 7d",
                    remaining = 0.42,
                    resetsAt = now.plusSeconds(86400 * 3).toString(),
                ),
            ),
        ),
        quotaPause = QuotaPause(
            since = now.minusSeconds(600).toString(),
            until = now.plusSeconds(2700).toString(),
            windows = listOf("opus_5h"),
        ),
    )

    private val atlasOffline = atlasWithConsole.copy(
        online = false,
        since = now.minusSeconds(5400).toString(),
    )

    private val controlLauncher = LauncherInfo(
        id = "devbox-1-launcher",
        host = "devbox-1",
        terminal = "control",
        sessions = listOf(
            LauncherSession(
                name = "koine-claude-billing-a1b2c3",
                client = "claude",
                project = "/workspace/acme/services/billing-api",
                startedAt = now.minusSeconds(3500).toString(),
            ),
        ),
    )

    private val viewOnlyLauncher = controlLauncher.copy(terminal = "view")

    private val waitingAlert = WaitingAlert(
        agent = "acme:dev-atlas",
        id = "wait-1",
        kind = "terminal",
        since = now.minusSeconds(420).toString(),
        tool = "bash",
        command = "cargo test -p billing-api",
    )

    @Test
    fun tappingChatHeaderOpensAgentDetail() {
        var opened = false
        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    ChatThreadScreen(
                        target = ChatTarget.Agent("acme:dev-atlas"),
                        title = "Atlas",
                        subtitle = "Online · Devbox Alpha",
                        isOnline = true,
                        group = null,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        messages = emptyList(),
                        failedMessages = emptyList(),
                        attachmentsEnabled = false,
                        draftText = "",
                        pendingAttachments = emptyList(),
                        isLoading = false,
                        isSending = false,
                        errorMessage = null,
                        onBack = {},
                        onRefresh = {},
                        onDraftChange = {},
                        onPickAttachment = {},
                        onRemoveAttachment = {},
                        onSend = {},
                        onRetryFailed = {},
                        onDiscardFailed = {},
                        onDownloadAttachment = {},
                        onOpenAgentDetail = { opened = true },
                    )
                }
            }
        }

        composeRule.onNodeWithTag("agent_detail_header").assertIsDisplayed().performClick()
        assertTrue(opened)
    }

    @Test
    fun waitingHintInSheetWithConsoleShowsOpenBelow() {
        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    AgentDetailSheet(
                        agentIdentity = atlasWithConsole.identity,
                        card = atlasWithConsole,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        adminAgents = emptyList(),
                        hostLabels = hostLabels,
                        groups = emptyList(),
                        role = null,
                        waitingAlerts = listOf(waitingAlert),
                        launchers = listOf(controlLauncher),
                        onOpenConsole = {},
                        onDismiss = {},
                        nowMs = nowMs,
                    )
                }
            }
        }

        composeRule.onNodeWithText("Open it below.").assertIsDisplayed()
        composeRule.onNodeWithText("No terminal in the mobile app — check it on Devbox Alpha.")
            .assertDoesNotExist()
    }

    @Test
    fun waitingHintInSheetWithoutConsoleShowsCheckMachine() {
        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    AgentDetailSheet(
                        agentIdentity = atlasWithConsole.identity,
                        card = atlasWithConsole,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        adminAgents = emptyList(),
                        hostLabels = hostLabels,
                        groups = emptyList(),
                        role = null,
                        waitingAlerts = listOf(waitingAlert),
                        launchers = emptyList(),
                        onOpenConsole = {},
                        onDismiss = {},
                        nowMs = nowMs,
                    )
                }
            }
        }

        composeRule.onNodeWithText("No terminal in the mobile app — check it on Devbox Alpha.")
            .assertIsDisplayed()
        composeRule.onNodeWithText("Open it below.").assertDoesNotExist()
    }

    @Test
    fun waitingHintInChatBannerReflectsConsoleAvailability() {
        var hasConsole by mutableStateOf(true)
        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    ChatThreadScreen(
                        target = ChatTarget.Agent(atlasWithConsole.identity),
                        title = "Atlas",
                        subtitle = "Online · Devbox Alpha",
                        isOnline = true,
                        group = null,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        messages = emptyList(),
                        failedMessages = emptyList(),
                        attachmentsEnabled = false,
                        draftText = "",
                        pendingAttachments = emptyList(),
                        isLoading = false,
                        isSending = false,
                        errorMessage = null,
                        onBack = {},
                        onRefresh = {},
                        onDraftChange = {},
                        onPickAttachment = {},
                        onRemoveAttachment = {},
                        onSend = {},
                        onRetryFailed = {},
                        onDiscardFailed = {},
                        onDownloadAttachment = {},
                        waitingAlerts = listOf(waitingAlert),
                        hostLabels = hostLabels,
                        hasConsoleAvailable = hasConsole,
                    )
                }
            }
        }

        composeRule.onNodeWithText("Tap the agent's name to open its console.").assertIsDisplayed()
        composeRule.onNodeWithText("No terminal in the mobile app — check it on Devbox Alpha.")
            .assertDoesNotExist()

        hasConsole = false
        composeRule.waitForIdle()

        composeRule.onNodeWithText("No terminal in the mobile app — check it on Devbox Alpha.")
            .assertIsDisplayed()
        composeRule.onNodeWithText("Tap the agent's name to open its console.").assertDoesNotExist()
    }

    @Test
    fun z_openConsoleAndCopyDirectoryWork() {
        var openedMatch: AgentTerminalMatch? = null
        var copiedCwd: String? = null

        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    AgentDetailSheet(
                        agentIdentity = atlasWithConsole.identity,
                        card = atlasWithConsole,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        adminAgents = emptyList(),
                        hostLabels = hostLabels,
                        groups = sampleGroups,
                        role = sampleRole,
                        waitingAlerts = emptyList(),
                        launchers = listOf(controlLauncher),
                        onOpenConsole = { openedMatch = it },
                        onDismiss = {},
                        onCwdCopied = { copiedCwd = it },
                        nowMs = nowMs,
                    )
                }
            }
        }

        composeRule.onNodeWithTag("agent_detail_console_btn").assertIsDisplayed().performClick()
        assertEquals("koine-claude-billing-a1b2c3", openedMatch?.session?.name)

        composeRule.onNodeWithTag("agent_detail_cwd_value").performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithTag("agent_detail_copy_cwd_btn").performClick()
        assertEquals("/workspace/acme/services/billing-api", copiedCwd)
    }

    @Test
    fun viewOnlyLauncherShowsViewConsoleAndMultipleSessionsOpensPicker() {
        val multiLauncher = controlLauncher.copy(
            terminal = "view",
            sessions = listOf(
                LauncherSession(
                    name = "koine-claude-billing-1",
                    client = "claude",
                    project = "/workspace/acme/services/billing-api",
                    startedAt = now.minusSeconds(3000).toString(),
                ),
                LauncherSession(
                    name = "koine-claude-billing-2",
                    client = "claude",
                    project = "/workspace/acme/services/billing-api",
                    startedAt = now.minusSeconds(600).toString(),
                ),
            ),
        )
        var chosen: AgentTerminalMatch? = null

        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    AgentDetailSheet(
                        agentIdentity = atlasWithConsole.identity,
                        card = atlasWithConsole,
                        cards = mapOf(atlasWithConsole.identity to atlasWithConsole),
                        adminAgents = emptyList(),
                        hostLabels = hostLabels,
                        groups = emptyList(),
                        role = null,
                        waitingAlerts = emptyList(),
                        launchers = listOf(multiLauncher),
                        onOpenConsole = { chosen = it },
                        onDismiss = {},
                        nowMs = nowMs,
                    )
                }
            }
        }

        composeRule.onNodeWithText("View console").assertIsDisplayed().performClick()
        composeRule.onNodeWithTag("agent_detail_session_picker").assertIsDisplayed()
        composeRule.onNodeWithTag("agent_detail_session_koine-claude-billing-2").performClick()
        assertEquals("koine-claude-billing-2", chosen?.session?.name)
    }

    @Test
    fun hidesMissingFieldsAndUpdatesLive() {
        var liveCard by mutableStateOf(
            AgentCard(
                id = "dev-min",
                namespace = "acme",
                alias = "Minimal",
                kind = "",
                host = "",
                cwd = "",
                online = true,
                version = null,
            ),
        )

        composeRule.setContent {
            WithLocale("en") {
                KoineTheme(darkTheme = false) {
                    AgentDetailSheet(
                        agentIdentity = liveCard.identity,
                        card = liveCard,
                        cards = mapOf(liveCard.identity to liveCard),
                        adminAgents = emptyList(),
                        hostLabels = emptyMap(),
                        groups = emptyList(),
                        role = null,
                        waitingAlerts = emptyList(),
                        launchers = emptyList(),
                        onOpenConsole = {},
                        onDismiss = {},
                        nowMs = nowMs,
                    )
                }
            }
        }

        composeRule.onNodeWithText("Online").assertIsDisplayed()
        composeRule.onNodeWithTag("agent_detail_console_unavailable").assertIsDisplayed()
        composeRule.onNodeWithTag("agent_detail_quota_section").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_cwd_value").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_machine").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_role").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_groups").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_version").assertDoesNotExist()

        liveCard = liveCard.copy(online = false, since = now.minusSeconds(1200).toString())
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("agent_detail_console_unavailable").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_detail_console_btn").assertDoesNotExist()
    }

    @Test
    fun a_screenshotConsoleLight() {
        renderSheet(
            card = atlasWithConsole,
            launchers = listOf(controlLauncher),
            waiting = emptyList(),
            dark = false,
            filename = "agent_detail_console_light.png",
        )
    }

    @Test
    fun a_screenshotConsoleDark() {
        renderSheet(
            card = atlasWithConsole,
            launchers = listOf(controlLauncher),
            waiting = emptyList(),
            dark = true,
            filename = "agent_detail_console_dark.png",
        )
    }

    @Test
    fun a_screenshotNoConsoleLight() {
        renderSheet(
            card = atlasWithConsole,
            launchers = emptyList(),
            waiting = listOf(waitingAlert),
            dark = false,
            filename = "agent_detail_no_console_light.png",
        )
    }

    @Test
    fun a_screenshotNoConsoleDark() {
        renderSheet(
            card = atlasWithConsole,
            launchers = emptyList(),
            waiting = listOf(waitingAlert),
            dark = true,
            filename = "agent_detail_no_console_dark.png",
        )
    }

    @Test
    fun a_screenshotQuotaPauseLight() {
        renderSheet(
            card = atlasPaused,
            launchers = listOf(viewOnlyLauncher),
            waiting = emptyList(),
            dark = false,
            filename = "agent_detail_quota_pause_light.png",
        )
    }

    @Test
    fun a_screenshotQuotaPauseDark() {
        renderSheet(
            card = atlasPaused,
            launchers = listOf(viewOnlyLauncher),
            waiting = emptyList(),
            dark = true,
            filename = "agent_detail_quota_pause_dark.png",
        )
    }

    @Test
    fun a_screenshotOfflineLight() {
        renderSheet(
            card = atlasOffline,
            launchers = listOf(controlLauncher),
            waiting = emptyList(),
            dark = false,
            filename = "agent_detail_offline_light.png",
        )
    }

    @Test
    fun a_screenshotOfflineDark() {
        renderSheet(
            card = atlasOffline,
            launchers = listOf(controlLauncher),
            waiting = emptyList(),
            dark = true,
            filename = "agent_detail_offline_dark.png",
        )
    }

    private fun renderSheet(
        card: AgentCard,
        launchers: List<LauncherInfo>,
        waiting: List<WaitingAlert>,
        dark: Boolean,
        filename: String,
    ) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    AgentDetailSheet(
                        agentIdentity = card.identity,
                        card = card,
                        cards = mapOf(card.identity to card),
                        adminAgents = listOf(
                            AdminAgentRecord(
                                id = card.identity,
                                namespace = card.namespace,
                                agentId = card.id,
                                enabled = true,
                                machine = "devbox-1",
                            ),
                        ),
                        hostLabels = hostLabels,
                        groups = sampleGroups,
                        role = sampleRole,
                        waitingAlerts = waiting,
                        launchers = launchers,
                        onOpenConsole = {},
                        onDismiss = {},
                        nowMs = nowMs,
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
        Thread.sleep(700)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = instrumentation.targetContext.getExternalFilesDir("screenshots")
            ?: instrumentation.targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }
}
