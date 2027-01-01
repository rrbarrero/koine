package dev.koine.android.ui

import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.Density
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.approvals.QuestionChoice
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ApprovalOption
import dev.koine.android.data.model.ApprovalQuestion
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.approvals.ApprovalReviewScreen
import dev.koine.android.ui.approvals.ApprovalsScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/** Plans and questions of Claude Code (0.11.0). All data is invented. */
class Android0110ClaudeApprovalsTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()

    private val cards = mapOf(
        "team:m-ann" to AgentCard(
            id = "m-ann", namespace = "team", alias = "Ann", kind = "claude", host = "box-1", online = true,
        ),
    )

    private fun ago(minutes: Long) = Instant.now().minusSeconds(minutes * 60).toString()

    private val plan = ApprovalItem(
        id = "plan",
        agent = "team:m-ann",
        tool = "ExitPlanMode",
        summary = "Move the invoices to the new store",
        cwd = "/workspace/app",
        expiresAt = Instant.now().plusSeconds(3 * 3600).toString(),
        askedAt = ago(12),
        ringAt = ago(11),
        detail = buildString {
            append("# Move the invoices to the new store\n\nThe old one stays until the last step.\n\n")
            for (step in 1..30) {
                append("## Step $step\n\n- Copy batch $step\n  - Check its totals with `make totals`\n\n")
                append("```sh\n./bin/move --batch $step --dry-run --report /workspace/app/reports/batch-$step.json\n```\n\n")
            }
            append("| Risk | What we do |\n|---|---|\n| A batch fails | It is undone |\n\nTHE LAST LINE")
        },
    )

    private val question = ApprovalItem(
        id = "ask",
        agent = "team:m-ann",
        tool = "AskUserQuestion",
        summary = "Which store should it use?\nWhich checks run on each change?",
        cwd = "/workspace/app",
        expiresAt = Instant.now().plusSeconds(3 * 3600).toString(),
        askedAt = ago(0),
        ringAt = Instant.now().plusSeconds(30).toString(),
        questions = listOf(
            ApprovalQuestion(
                "Which store should it use?",
                listOf(
                    ApprovalOption("SQLite", "One file, nothing to run."),
                    ApprovalOption("Postgres", "Needs its own server."),
                ),
            ),
            ApprovalQuestion(
                "Which checks run on each change?",
                listOf(ApprovalOption("Lint"), ApprovalOption("Unit tests"), ApprovalOption("End to end", "Slow.")),
                multiple = true,
            ),
        ),
    )

    private fun show(
        item: ApprovalItem,
        dark: Boolean,
        fontScale: Float = 1f,
        onApprove: (Map<String, QuestionChoice>) -> Unit = {},
        onDeny: (String?) -> Unit = {},
    ) {
        composeRule.setContent {
            val density = LocalDensity.current
            CompositionLocalProvider(LocalDensity provides Density(density.density, fontScale)) {
                KoineTheme(darkTheme = dark) {
                    var choices by remember { mutableStateOf(emptyMap<String, QuestionChoice>()) }
                    fun of(q: ApprovalQuestion) = choices[q.question] ?: QuestionChoice()
                    ApprovalReviewScreen(
                        item = item,
                        agentName = "Ann",
                        machineLabel = "Workstation",
                        choices = choices,
                        isDeciding = false,
                        errorMessage = null,
                        onBack = {},
                        onApprove = { onApprove(choices) },
                        onDeny = onDeny,
                        onToggleOption = { q, l -> choices = choices + (q.question to ApprovalLogic.toggleOption(q, of(q), l)) },
                        onWriteAnswer = { q, t -> choices = choices + (q.question to ApprovalLogic.writeOther(q, of(q), t)) },
                    )
                }
            }
        }
    }

    @Test
    fun theListOffersToReadAPlanAndNeverToApproveIt() {
        var opened: String? = null
        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ApprovalsScreen(
                    approvals = listOf(plan, question),
                    cards = cards,
                    hostLabels = mapOf("box-1" to "Workstation"),
                    isLoading = false,
                    decidingIds = emptySet(),
                    errorMessage = null,
                    onRefresh = {},
                    onApprove = {},
                    onDeny = { _, _ -> },
                    onDismissError = {},
                    onReview = { opened = it.id },
                )
            }
        }
        composeRule.onNodeWithTag("approve_btn_plan").assertDoesNotExist()
        composeRule.onNodeWithTag("approve_btn_ask").assertDoesNotExist()
        capture("claude_list_light")
        composeRule.onNodeWithTag("review_btn_plan").performClick()
        assertEquals("plan", opened)
    }

    @Test
    fun aPlanIsApprovedOnlyAfterItsLastLine() {
        var approved = false
        show(plan, dark = true, onApprove = { approved = true })
        composeRule.onNodeWithTag("review_approve").assertDoesNotExist()
        capture("claude_plan_top_dark")
        composeRule.onNodeWithTag("approval_review_list").performScrollToNode(hasTestTag("review_deny"))
        capture("claude_plan_end_dark")
        composeRule.onNodeWithTag("review_approve").assertIsDisplayed().performClick()
        assertTrue(approved)
    }

    @Test
    fun aPlanIsSentBackWithWhatToChange() {
        var reason: String? = null
        show(plan, dark = false, fontScale = 1.8f, onDeny = { reason = it })
        capture("claude_plan_top_light_large")
        composeRule.onNodeWithTag("approval_review_list").performScrollToNode(hasTestTag("review_deny"))
        capture("claude_plan_end_light_large")
        composeRule.onNodeWithTag("review_deny").performClick()
        composeRule.onNodeWithTag("deny_reason_input").performTextInput("Smaller batches")
        composeRule.onNodeWithTag("deny_confirm_btn").performClick()
        assertEquals("Smaller batches", reason)
    }

    @Test
    fun questionsAreSentOnceEachHasAnAnswer() {
        var sent: Map<String, String>? = null
        show(question, dark = false, onApprove = { sent = ApprovalLogic.answers(question, it) })
        val list = composeRule.onNodeWithTag("approval_review_list")
        composeRule.onNodeWithTag("q0_option_1").performClick()
        capture("claude_question_light")
        list.performScrollToNode(hasTestTag("review_approve"))
        composeRule.onNodeWithTag("review_approve").assertIsNotEnabled()
        list.performScrollToNode(hasTestTag("q1_option_0"))
        composeRule.onNodeWithTag("q1_option_0").performClick()
        list.performScrollToNode(hasTestTag("q1_option_2"))
        composeRule.onNodeWithTag("q1_option_2").performClick()
        list.performScrollToNode(hasTestTag("review_deny"))
        composeRule.onNodeWithTag("review_approve").assertIsEnabled().performClick()
        assertEquals(
            mapOf(
                "Which store should it use?" to "Postgres",
                "Which checks run on each change?" to "Lint, End to end",
            ),
            sent,
        )
    }

    @Test
    fun whatIsAnsweredElsewhereClosesItsScreenAndWhatIsReadHereIsSentWhole() = runBlocking {
        val bodies = CopyOnWriteArrayList<String>()
        val vm = viewModel(bodies)
        vm.handleSseEvent(SseEvent.Approvals(listOf(plan, question)))

        vm.openApproval(question)
        vm.toggleApprovalOption(question, question.questions[0], "SQLite")
        vm.approveReviewed(question)
        delay(200)
        assertTrue("one question has no answer", bodies.isEmpty())
        vm.handleSseEvent(SseEvent.Approvals(listOf(plan)))
        assertNull(vm.uiState.value.openApprovalId)
        assertNotNull(vm.uiState.value.toastMessage)
        assertTrue(vm.uiState.value.approvalChoices.isEmpty())

        vm.approve(plan)
        delay(200)
        assertTrue("never from the list", bodies.isEmpty())
        vm.openApproval(plan)
        vm.approveReviewed(plan)
        repeat(40) { if (bodies.isEmpty()) delay(50) }
        assertEquals("""{"approved":true,"whole":true}""", bodies.single())
    }

    private fun viewModel(bodies: MutableList<String>): AppViewModel {
        val app = instrumentation.targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            val req = chain.request()
            val path = req.url.encodedPath
            val (code, body) = when {
                path == "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"c1","expires_at":"2099-01-01T00:00:00Z"}"""
                path.startsWith("/api/v1/admin/approvals/") -> {
                    bodies += Buffer().also { req.body?.writeTo(it) }.readUtf8()
                    204 to ""
                }
                else -> 200 to "[]"
            }
            Response.Builder().request(req).protocol(Protocol.HTTP_1_1).code(code).message("OK")
                .body(body.toResponseBody("application/json".toMediaType())).build()
        }.build()
        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "s1", "admin")
            override fun saveLastServerUrl(serverUrl: String) = Unit
            override fun loadLastServerUrl(): String = baseUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val http = KoineHttpClient(storage = storage, allowDevLocalhostTls = false, customClient = client)
        runBlocking { http.restoreSession() }
        return AppViewModel(app, http, KoineSseClient(http.sseClient), BiometricDeviceStore(app), autoRestoreSession = false)
    }

    private fun capture(name: String) {
        composeRule.waitForIdle()
        instrumentation.waitForIdleSync()
        SystemClock.sleep(300)
        val bitmap: Bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "screenshots").apply { mkdirs() }
        FileOutputStream(File(dir, "$name.png")).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
