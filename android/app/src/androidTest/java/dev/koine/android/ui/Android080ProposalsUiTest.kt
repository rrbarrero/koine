package dev.koine.android.ui

import android.graphics.Bitmap
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.R
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalOpenTask
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.agents.AgentsScreen
import dev.koine.android.ui.proposals.ProposalsScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/**
 * Instrumented UI, behavior, and screenshot tests for Android 0.8.0 Proposals & Roles.
 * All data is invented (team:m-ann, team:m-bob, team:m-cid, ops, web).
 */
class Android080ProposalsUiTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private val targetContext get() = instrumentation.targetContext

    private val sampleCards = mapOf(
        "team:m-ann" to AgentCard(
            id = "m-ann",
            namespace = "team",
            alias = "Ann",
            kind = "claude",
            host = "dev-box",
            cwd = "/workspace/app",
            online = true,
        ),
        "team:m-bob" to AgentCard(
            id = "m-bob",
            namespace = "team",
            alias = "Bob",
            kind = "codex",
            host = "dev-box",
            cwd = "/workspace/ops",
            online = true,
        ),
        "team:m-cid" to AgentCard(
            id = "m-cid",
            namespace = "team",
            alias = "Cid",
            kind = "gemini",
            host = "dev-box",
            cwd = "/workspace/web",
            online = false,
        ),
    )

    private val sampleGroups = listOf(
        GroupInfo(
            id = "team:ops",
            namespace = "team",
            name = "ops",
            alias = "Operations",
            description = "Deploys and monitoring",
            members = listOf("m-ann", "m-bob"),
        ),
    )

    private fun sampleOverview(): ProposalsOverview = ProposalsOverview(
        open = listOf(
            Proposal(
                id = "pr-001",
                agent = "team:m-ann",
                state = "open",
                reason = "Bob handles production releases now\u200B.",
                items = listOf(
                    ProposalItem(
                        kind = "set_role",
                        agent = "m-bob",
                        role = "Production deploys and rollbacks\u200B.",
                        before = ProposalSnapshot(role = "Staging only"),
                        now = ProposalSnapshot(role = "Staging only"),
                        others = true,
                        outOfDate = false,
                    ),
                ),
                createdAt = "2026-12-30T10:00:00Z",
                expiresAt = "2027-01-06T10:00:00Z",
                outOfDate = false,
                version = "v1",
            ),
            Proposal(
                id = "pr-002",
                agent = "team:m-bob",
                state = "open",
                reason = "Old group is retired.",
                items = listOf(
                    ProposalItem(
                        kind = "delete_group",
                        group = "ops",
                        before = ProposalSnapshot(),
                        now = ProposalSnapshot(
                            description = "Deploys and monitoring",
                            members = listOf("m-ann", "m-bob"),
                            coordinator = "m-ann",
                            openTasks = listOf(
                                ProposalOpenTask(id = "t-1", title = "Rotate staging keys"),
                            ),
                        ),
                        others = false,
                        outOfDate = false,
                    ),
                ),
                createdAt = "2026-12-30T10:10:00Z",
                expiresAt = "2027-01-06T10:10:00Z",
                outOfDate = false,
                version = "v2",
            ),
            Proposal(
                id = "pr-003",
                agent = "team:m-cid",
                state = "open",
                reason = "Out of date proposal",
                items = listOf(
                    ProposalItem(
                        kind = "describe_group",
                        group = "ops",
                        description = "Proposed text",
                        before = ProposalSnapshot(description = "Original"),
                        now = ProposalSnapshot(description = "Edited by operator"),
                        others = true,
                        outOfDate = true,
                    ),
                ),
                createdAt = "2026-12-30T10:15:00Z",
                expiresAt = "2027-01-06T10:15:00Z",
                outOfDate = true,
                version = "v3",
            ),
        ),
        decided = listOf(
            Proposal(
                id = "pr-000",
                agent = "team:m-bob",
                state = "approved",
                reason = "Setup",
                items = listOf(
                    ProposalItem(kind = "rename_group", group = "ops", shownName = "Operations"),
                ),
                decidedAt = "2026-12-29T18:00:00Z",
                decidedBy = "admin",
                note = "Looks good",
            ),
        ),
        roles = listOf(
            RoleRecord(
                agent = "team:m-ann",
                role = "Coordinates releases and reviews PRs.",
                updatedAt = "2026-12-29T12:00:00Z",
                updatedBy = "admin",
            ),
            RoleRecord(
                agent = "team:m-bob",
                role = "Staging only",
                updatedAt = "2026-12-28T09:00:00Z",
                updatedBy = "admin",
            ),
        ),
    )

    @Test
    fun proposalsListAndEditAndDeleteConfirmScreenshotsAndGuards() {
        var overview by mutableStateOf(sampleOverview())

        composeRule.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = overview,
                    cards = sampleCards,
                    groups = sampleGroups,
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = null,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = {},
                    onApprove = { _, _, _ -> },
                    onReject = { _, _, _ -> },
                    onBack = {},
                )
            }
        }

        composeRule.waitForIdle()
        // Proposal 1 is healthy -> Approve enabled
        composeRule.onNodeWithTag("proposal_approve_pr-001").assertIsEnabled()
        // Invisible char U+200B is flagged
        composeRule.onAllNodesWithText("U+200B", substring = true).onFirst().assertIsDisplayed()
        saveScreenshot("080_proposals_list.png")

        // Open Edit on pr-001
        composeRule.onNodeWithTag("proposal_edit_pr-001").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_text_0")
            .performTextReplacement("Production deploys only (edited by operator)")
        composeRule.waitForIdle()

        // Simulate SSE update changing pr-001 version while editing:
        // must keep user's text AND show the version-changed warning!
        composeRule.runOnIdle {
            overview = overview.copy(
                open = overview.open.map { p ->
                    if (p.id == "pr-001") p.copy(version = "v1-server-updated") else p
                },
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Production deploys only (edited by operator)").assertIsDisplayed()
        composeRule.onNodeWithText(
            targetContext.getString(R.string.proposals_edit_version_changed),
        ).assertIsDisplayed()
        saveScreenshot("080_proposals_edit.png")

        // Cancel back to list (confirms discard because text was edited)
        composeRule.onNodeWithTag("proposal_edit_cancel_btn").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_edit_discard_confirm").performClick()
        composeRule.waitForIdle()

        // Delete group proposal has NO Edit button and opens explicit confirmation with members & open tasks
        composeRule.onNodeWithTag("proposal_edit_pr-002").assertDoesNotExist()
        composeRule.onNodeWithTag("proposal_approve_pr-002").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onAllNodesWithText("Rotate staging keys", substring = true).onFirst().assertIsDisplayed()
        composeRule.onNodeWithTag("delete_group_confirm_btn").assertIsDisplayed()
        saveScreenshot("080_proposals_delete_confirm.png")
    }

    @Test
    fun agentsScreenHidesProposalsWhenUnsupportedAndOpensRoleEditor() {
        var supported by mutableStateOf(false)
        val roles = sampleOverview().roles.associateBy { it.agent }

        composeRule.setContent {
            KoineTheme {
                AgentsScreen(
                    cards = sampleCards,
                    adminAgents = listOf(
                        AdminAgentRecord(id = "team:m-ann", namespace = "team", agentId = "m-ann", machine = "dev-box"),
                        AdminAgentRecord(id = "team:m-bob", namespace = "team", agentId = "m-bob", machine = "dev-box"),
                    ),
                    hostLabels = mapOf("dev-box" to "Workstation"),
                    approvals = emptyList(),
                    onRefresh = {},
                    onOpenChat = {},
                    onOpenApprovals = {},
                    proposalsSupported = supported,
                    openProposalsCount = 3,
                    rolesByAgent = roles,
                    showOfflineAgents = true,
                )
            }
        }

        composeRule.waitForIdle()
        // Hidden when proposalsSupported == false
        composeRule.onNodeWithTag("agents_proposals_entry").assertDoesNotExist()
        composeRule.onNodeWithTag("agent_role_btn_team:m-ann").assertDoesNotExist()

        // Visible when proposalsSupported == true
        composeRule.runOnIdle { supported = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("agents_proposals_entry").assertIsDisplayed()
        composeRule.onNodeWithTag("agent_role_btn_team:m-ann").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("role_editor_input").assertIsDisplayed()
        composeRule.onNodeWithTag("role_editor_notify").assertIsDisplayed()
        saveScreenshot("080_roles_editor.png")
    }

    @Test
    fun outOfDateAndProblemProposalsDisableApproveAsIs() {
        val overview = ProposalsOverview(
            open = listOf(
                Proposal(
                    id = "pr-ood",
                    agent = "team:m-ann",
                    reason = "stale",
                    items = listOf(
                        ProposalItem(
                            kind = "set_role",
                            agent = "m-bob",
                            role = "Ops",
                            outOfDate = true,
                        ),
                    ),
                    outOfDate = true,
                    version = "v1",
                ),
                Proposal(
                    id = "pr-prob",
                    agent = "team:m-ann",
                    reason = "missing",
                    items = listOf(
                        ProposalItem(
                            kind = "set_role",
                            agent = "m-ghost",
                            role = "Ops",
                            now = ProposalSnapshot(problem = "agent not found"),
                        ),
                    ),
                    outOfDate = false,
                    version = "v2",
                ),
            ),
        )

        composeRule.setContent {
            KoineTheme {
                ProposalsScreen(
                    overview = overview,
                    cards = sampleCards,
                    groups = sampleGroups,
                    isLoading = false,
                    loadErrorMessage = null,
                    actionErrorMessage = null,
                    decidingIds = emptySet(),
                    onRefresh = {},
                    onDismissActionError = {},
                    onApprove = { _, _, _ -> },
                    onReject = { _, _, _ -> },
                    onBack = {},
                )
            }
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithTag("proposal_approve_pr-ood").assertIsNotEnabled()
        composeRule.onNodeWithTag("proposal_approve_pr-prob").assertIsNotEnabled()
    }

    @Test
    fun approveConflictAndNetworkErrorReloadProposalsAndExplainClearly() = runBlocking {
        val proposalGets = AtomicInteger(0)
        val approveCalls = AtomicInteger(0)

        val app = targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                when {
                    path == "/api/v1/auth/session" -> okJson(
                        req,
                        200,
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}""",
                        jsonType,
                    )
                    path == "/api/v1/admin/proposals" -> {
                        proposalGets.incrementAndGet()
                        okJson(req, 200, """{"open":[],"decided":[],"roles":[]}""", jsonType)
                    }
                    path == "/api/v1/admin/proposals/pr-1/approve" -> {
                        if (approveCalls.incrementAndGet() == 1) {
                            okJson(req, 409, """{"error":"already decided"}""", jsonType)
                        } else {
                            throw IOException("connection dropped")
                        }
                    }
                    path in setOf("/api/v1/admin/approvals", "/api/v1/admin/groups", "/api/v1/admin/agents") ->
                        okJson(req, 200, "[]", jsonType)
                    path == "/api/v1/admin/conversations" ->
                        okJson(req, 200, """{"agents":[],"groups":[],"favorites":[]}""", jsonType)
                    else -> okJson(req, 200, "{}", jsonType)
                }
            }
            .build()

        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "sess1", "admin")
            override fun saveLastServerUrl(serverUrl: String) = Unit
            override fun loadLastServerUrl(): String = baseUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val httpClient = KoineHttpClient(storage = storage, allowDevLocalhostTls = false, customClient = fakeOkHttp)
        val vm = AppViewModel(
            application = app,
            httpClient = httpClient,
            sseClient = KoineSseClient(httpClient.sseClient),
            biometricStore = BiometricDeviceStore(app),
            autoRestoreSession = true,
        )

        waitUntil { vm.uiState.value.session != null && proposalGets.get() >= 1 }
        val beforeConflictGets = proposalGets.get()
        val p = Proposal(
            id = "pr-1",
            agent = "team:m-ann",
            items = listOf(ProposalItem(kind = "set_role", agent = "m-bob", role = "Ops")),
            version = "v1",
        )

        // 409 Conflict reloads proposals and explains conflict
        vm.approveProposal(p, editedChanges = null)
        waitUntil { proposalGets.get() > beforeConflictGets && vm.uiState.value.proposalActionErrorMessage != null }
        assertEquals(
            targetContext.getString(R.string.proposals_error_conflict),
            vm.uiState.value.proposalActionErrorMessage,
        )

        // Network error reloads proposals and explains uncertainty (does not claim not applied)
        val beforeNetGets = proposalGets.get()
        vm.approveProposal(p, editedChanges = null)
        waitUntil { proposalGets.get() > beforeNetGets && vm.uiState.value.decidingProposalIds.isEmpty() }
        assertNotNull(vm.uiState.value.proposalActionErrorMessage)
        assertEquals(
            targetContext.getString(R.string.proposals_error_network_uncertain),
            vm.uiState.value.proposalActionErrorMessage,
        )
    }

    private fun okJson(
        request: okhttp3.Request,
        code: Int,
        body: String,
        mediaType: okhttp3.MediaType,
    ): Response = Response.Builder()
        .request(request)
        .protocol(Protocol.HTTP_1_1)
        .code(code)
        .message(if (code in 200..299) "OK" else "Error")
        .body(body.toResponseBody(mediaType))
        .build()

    private suspend fun waitUntil(timeoutMs: Long = 5_000L, predicate: () -> Boolean) {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            if (predicate()) return
            delay(30)
        }
        assertTrue("Condition not met within ${timeoutMs}ms", predicate())
    }

    private fun saveScreenshot(filename: String) {
        composeRule.waitForIdle()
        Thread.sleep(600)
        val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = targetContext.getExternalFilesDir("screenshots") ?: targetContext.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }
}
