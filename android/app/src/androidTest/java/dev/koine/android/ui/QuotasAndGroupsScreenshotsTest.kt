package dev.koine.android.ui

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
import dev.koine.android.data.model.AgentQuota
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.NamespaceRecord
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.model.QuotaWindow
import dev.koine.android.ui.agents.QuotaDetailSheet
import dev.koine.android.ui.agents.QuotasScreen
import dev.koine.android.ui.chats.CreateGroupScreen
import dev.koine.android.ui.chats.CreateGroupUiState
import dev.koine.android.ui.chats.GroupDetailSheet
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Rule
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.Locale

class QuotasAndGroupsScreenshotsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val now = Instant.parse("2026-12-28T10:00:00Z")
    private val nowMs = now.toEpochMilli()

    private val cards = mapOf(
        "default:mac-claude" to AgentCard(
            id = "mac-claude",
            namespace = "default",
            kind = "claude",
            host = "macbook",
            cwd = "/workspace/koine",
            alias = "reef",
            version = "0.26.0",
            online = true,
            quota = AgentQuota(
                source = "claude",
                plan = "Max",
                measuredAt = now.minusSeconds(120).toString(),
                windows = listOf(
                    QuotaWindow(
                        id = "opus_5h",
                        label = "Opus 5h",
                        remaining = 0.08,
                        resetsAt = now.plusSeconds(3900).toString(),
                    ),
                    QuotaWindow(
                        id = "opus_7d",
                        label = "Opus 7d",
                        remaining = 0.44,
                        resetsAt = now.plusSeconds(86400 * 3).toString(),
                    ),
                    QuotaWindow(
                        id = "sonnet_5h",
                        label = "Sonnet 5h",
                        remaining = 0.92,
                        resetsAt = now.plusSeconds(7200).toString(),
                        otherModel = true,
                    ),
                    QuotaWindow(
                        id = "extra",
                        label = "Extra",
                        remaining = 0.0,
                        disabled = true,
                    ),
                ),
            ),
            quotaPause = QuotaPause(
                since = now.minusSeconds(600).toString(),
                until = now.plusSeconds(3900).toString(),
                windows = listOf("opus_5h"),
            ),
        ),
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            cwd = "/workspace/rust/koine",
            alias = "bloom",
            version = "0.26.0",
            online = true,
            quota = AgentQuota(
                source = "codex",
                plan = "Pro",
                measuredAt = now.minusSeconds(180).toString(),
                windows = listOf(
                    QuotaWindow(
                        id = "5h",
                        label = "5h",
                        remaining = 0.36,
                        resetsAt = now.plusSeconds(5400).toString(),
                    ),
                    QuotaWindow(
                        id = "7d",
                        label = "7d",
                        remaining = 0.78,
                        resetsAt = now.plusSeconds(86400 * 4).toString(),
                    ),
                ),
            ),
        ),
        "default:ser5-claude" to AgentCard(
            id = "ser5-claude",
            namespace = "default",
            kind = "claude",
            host = "ser5",
            cwd = "/workspace/docs",
            alias = "wisp",
            version = "0.26.0",
            online = false,
            quota = AgentQuota(
                source = "claude",
                plan = "Pro",
                measuredAt = now.minusSeconds(2400).toString(),
                windows = listOf(
                    QuotaWindow(
                        id = "5h",
                        label = "5h",
                        remaining = 0.64,
                        resetsAt = now.minusSeconds(900).toString(),
                    ),
                ),
            ),
        ),
    )

    private val adminAgents = listOf(
        AdminAgentRecord(
            id = "default:cachyos-codex",
            namespace = "default",
            agentId = "cachyos-codex",
            enabled = true,
            machine = "cachyos",
            quotaOverrideUntil = now.plusSeconds(5400).toString(),
        ),
    )

    private val hostLabels = mapOf(
        "macbook" to "MacBook Air",
        "cachyos" to "Workstation",
        "ser5" to "Home Server",
    )

    private val sampleGroup = GroupInfo(
        id = "default:equipo-movil",
        namespace = "default",
        name = "equipo-movil",
        description = "Coordinación de la app Android y revisiones de interfaz.",
        members = listOf("mac-claude", "cachyos-codex"),
    )

    @Test
    fun capture01AgentsWithQuotasLight() = renderAgentsWithQuotas(dark = false, "qg_01_agents_light.png")

    @Test
    fun capture02AgentsWithQuotasDark() = renderAgentsWithQuotas(dark = true, "qg_02_agents_dark.png")

    @Test
    fun capture03QuotasOverviewLight() = renderQuotasOverview(dark = false, "qg_03_quotas_light.png")

    @Test
    fun capture04QuotasOverviewDark() = renderQuotasOverview(dark = true, "qg_04_quotas_dark.png")

    @Test
    fun capture05QuotaDetailLight() = renderQuotaDetail(dark = false, "qg_05_quota_detail_light.png")

    @Test
    fun capture06QuotaDetailDark() = renderQuotaDetail(dark = true, "qg_06_quota_detail_dark.png")

    @Test
    fun capture07CreateGroupLight() = renderCreateGroup(dark = false, "qg_07_create_group_light.png")

    @Test
    fun capture08CreateGroupDark() = renderCreateGroup(dark = true, "qg_08_create_group_dark.png")

    @Test
    fun capture09GroupDetailLight() = renderGroupDetail(dark = false, "qg_09_group_detail_light.png")

    @Test
    fun capture10GroupDetailDark() = renderGroupDetail(dark = true, "qg_10_group_detail_dark.png")

    private fun renderAgentsWithQuotas(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    MainShell(
                        username = "admin",
                        connectionIndicator = ConnectionIndicator.Live,
                        selectedTab = MainTab.Agents,
                        approvals = emptyList(),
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

    private fun renderQuotasOverview(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    QuotasScreen(
                        cards = cards,
                        adminAgents = adminAgents,
                        hostLabels = hostLabels,
                        onBack = {},
                        onRefresh = {},
                        nowMs = nowMs,
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderQuotaDetail(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    QuotaDetailSheet(
                        displayName = "reef",
                        identity = "default:mac-claude",
                        machineLabel = "MacBook Air",
                        card = cards["default:mac-claude"],
                        overrideUntil = null,
                        onDismiss = {},
                        nowMs = nowMs,
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderCreateGroup(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    CreateGroupScreen(
                        namespaces = listOf(NamespaceRecord(name = "default", enabledAgents = 3)),
                        cards = cards,
                        adminAgents = adminAgents,
                        hostLabels = hostLabels,
                        createState = CreateGroupUiState(),
                        onBack = {},
                        onCreate = { _, _, _, _ -> },
                        onRetryFailedMembers = {},
                        onOpenCreatedGroup = {},
                    )
                }
            }
        }
        saveScreenshot(filename)
    }

    private fun renderGroupDetail(dark: Boolean, filename: String) {
        composeRule.setContent {
            WithLocale("es") {
                KoineTheme(darkTheme = dark) {
                    GroupDetailSheet(
                        group = sampleGroup,
                        cards = cards,
                        adminAgents = adminAgents,
                        hostLabels = hostLabels,
                        mutatingMemberIds = emptySet(),
                        isDeleting = false,
                        onAddMember = {},
                        onRemoveMember = {},
                        onDeleteGroup = {},
                        onDismiss = {},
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
