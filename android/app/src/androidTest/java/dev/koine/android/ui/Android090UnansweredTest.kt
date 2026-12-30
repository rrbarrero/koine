package dev.koine.android.ui

import android.app.Notification
import android.app.NotificationManager
import android.graphics.Bitmap
import android.os.SystemClock
import android.service.notification.StatusBarNotification
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.approvals.ApprovalsScreen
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
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/**
 * Instrumented tests and screenshot for Android 0.9.0 Unanswered confirmations (contract 6.3).
 * All data is invented (team:m-ann, team:m-bob, Workstation).
 */
class Android090UnansweredTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private val context get() = instrumentation.targetContext
    private val notificationManager
        get() = context.getSystemService(NotificationManager::class.java)

    private val sampleCards = mapOf(
        "team:m-ann" to AgentCard(
            id = "m-ann",
            namespace = "team",
            alias = "Ann",
            kind = "claude",
            host = "box-1",
            cwd = "/workspace/app",
            online = true,
        ),
        "team:m-bob" to AgentCard(
            id = "m-bob",
            namespace = "team",
            alias = "Bob",
            kind = "codex",
            host = "box-1",
            cwd = "/workspace/ops",
            online = true,
        ),
    )

    private val sampleHostLabels = mapOf("box-1" to "Workstation")

    @After
    fun tearDown() {
        KoineNotificationHelper.cancelUnansweredNotification(context, "un-notif-1")
        KoineNotificationHelper.cancelUnansweredNotification(context, "un-notif-2")
    }

    @Test
    fun unansweredNotificationPrivacyAndWithdrawalOnReconcile() {
        val secretCmd = "SECRET_UNANSWERED_CMD"
        val u1 = UnansweredConfirmation(
            id = "un-notif-1",
            agent = "team:m-ann",
            tool = "run_command",
            command = secretCmd,
            notRun = true,
        )
        val u2 = UnansweredConfirmation(
            id = "un-notif-2",
            agent = "team:m-bob",
            tool = "write_file",
            command = "ANOTHER_SECRET",
            notRun = false,
        )

        KoineNotificationHelper.showUnansweredNotification(context, u1)
        KoineNotificationHelper.showUnansweredNotification(context, u2)

        val posted = awaitUnansweredNotifications(expectedCount = 2)
        assertEquals(2, posted.size)

        val n1 = posted.first { it.tag == KoineNotificationHelper.unansweredTag("un-notif-1") }.notification
        assertEquals(Notification.VISIBILITY_PRIVATE, n1.visibility)
        assertNotNull(n1.publicVersion)
        assertNotNull(n1.contentIntent)

        val pubTitle = n1.publicVersion.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val pubText = n1.publicVersion.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertFalse(pubTitle.contains("m-ann"))
        assertFalse(pubText.contains("m-ann"))
        assertFalse(pubText.contains(secretCmd))

        val privText = n1.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertFalse("Notification must never include command", privText.contains(secretCmd))

        // Reconcile when un-notif-1 is resolved/dismissed -> withdraws only un-notif-1
        KoineNotificationHelper.reconcileUnansweredNotifications(context, setOf("un-notif-2"))
        val remaining = awaitUnansweredNotifications(expectedCount = 1)
        assertEquals(listOf(KoineNotificationHelper.unansweredTag("un-notif-2")), remaining.map { it.tag })
    }

    @Test
    fun unansweredSectionShowsNotRunDistinctionRetryNoteAgainButtonDismissConfirmAndScreenshot() {
        val dismissed = mutableListOf<String>()
        val retried = mutableListOf<String>()
        val items = listOf(
            UnansweredConfirmation(
                id = "un-1",
                agent = "team:m-ann",
                at = "2026-12-30T09:00:00Z",
                host = "box-1",
                cwd = "/workspace/app",
                tool = "run_command",
                command = "cargo test --release",
                group = "shell",
                notRun = true,
                retriedAt = "2026-12-30T09:15:00Z",
                again = null,
            ),
            UnansweredConfirmation(
                id = "un-2",
                agent = "team:m-bob",
                at = "2026-12-30T08:40:00Z",
                host = "box-1",
                cwd = "/workspace/ops",
                tool = "write_file",
                command = "",
                group = "file_write",
                notRun = false,
                retriedAt = null,
                again = "ap-new-1",
            ),
        )

        composeRule.setContent {
            KoineTheme {
                ApprovalsScreen(
                    approvals = emptyList(),
                    cards = sampleCards,
                    hostLabels = sampleHostLabels,
                    isLoading = false,
                    decidingIds = emptySet(),
                    errorMessage = null,
                    onRefresh = {},
                    onApprove = {},
                    onDeny = { _, _ -> },
                    onDismissError = {},
                    unansweredConfirmations = items,
                    onRetryUnanswered = { retried += it.id },
                    onDismissUnanswered = { dismissed += it.id },
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithTag("approvals_unanswered_header").assertIsDisplayed()
        // Strict not_run distinction
        composeRule.onNodeWithText(context.getString(R.string.unanswered_not_run_true)).assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.unanswered_retry_note)).assertIsDisplayed()
        composeRule.onNodeWithTag("unanswered_retried_un-1").assertIsDisplayed()
        saveScreenshot("090_unanswered_approvals.png")

        // Tap Retry on un-1
        composeRule.onNodeWithTag("unanswered_retry_un-1").performClick()
        assertEquals(listOf("un-1"), retried)

        // Second card: not_run = false, empty command -> shows group, has `again` -> shows See new request, NO Retry
        composeRule.onNodeWithTag("unanswered_again_un-2").performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithText(context.getString(R.string.unanswered_not_run_false)).assertIsDisplayed()
        composeRule.onNodeWithText("file_write").assertIsDisplayed()
        composeRule.onNodeWithTag("unanswered_retry_un-2").assertDoesNotExist()

        // Secondary Dismiss asks for confirmation
        composeRule.onNodeWithTag("unanswered_dismiss_un-2").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("unanswered_dismiss_confirm").assertIsDisplayed().performClick()
        assertEquals(listOf("un-2"), dismissed)
    }

    @Test
    fun independent404HandlingAndRetryConflictAndNetworkReload() = runBlocking {
        val unansweredGets = AtomicInteger(0)
        val retryCalls = AtomicInteger(0)

        val app = context.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                when (path) {
                    "/api/v1/auth/session" -> okJson(
                        req,
                        200,
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}""",
                        jsonType,
                    )
                    // 0.33.1 scenario: waiting returns 404, unanswered returns 200
                    "/api/v1/admin/waiting" -> okJson(req, 404, """{"error":"not found"}""", jsonType)
                    "/api/v1/admin/confirmations/unanswered" -> {
                        unansweredGets.incrementAndGet()
                        okJson(
                            req,
                            200,
                            """{"total":1,"unanswered":[{"id":"un-1","agent":"team:m-ann","tool":"run_command","command":"cargo test","not_run":true}]}""",
                            jsonType,
                        )
                    }
                    "/api/v1/admin/confirmations/unanswered/un-1/retry" -> {
                        if (retryCalls.incrementAndGet() == 1) {
                            okJson(req, 409, """{"error":"agent is offline"}""", jsonType)
                        } else {
                            throw IOException("network dropped")
                        }
                    }
                    "/api/v1/admin/proposals" -> okJson(req, 200, """{"open":[],"decided":[],"roles":[]}""", jsonType)
                    "/api/v1/admin/approvals", "/api/v1/admin/groups", "/api/v1/admin/agents" -> okJson(req, 200, "[]", jsonType)
                    "/api/v1/admin/conversations" -> okJson(req, 200, """{"agents":[],"groups":[],"favorites":[]}""", jsonType)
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

        waitUntil { vm.uiState.value.unansweredSupported && vm.uiState.value.unansweredConfirmations.size == 1 }
        // Waiting 404 did not block Unanswered or cause any error
        assertFalse(vm.uiState.value.waitingSupported)
        assertEquals(null, vm.uiState.value.errorMessage)

        val item = vm.uiState.value.unansweredConfirmations.single()

        // 409 Conflict shows server error text and reloads
        val getsBefore409 = unansweredGets.get()
        vm.retryUnansweredConfirmation(item)
        waitUntil { unansweredGets.get() > getsBefore409 && vm.uiState.value.unansweredActionErrorMessage != null }
        assertEquals("agent is offline", vm.uiState.value.unansweredActionErrorMessage)

        // Network failure shows uncertain message (never says not requested) and reloads
        val getsBeforeNet = unansweredGets.get()
        vm.retryUnansweredConfirmation(item)
        waitUntil { unansweredGets.get() > getsBeforeNet && vm.uiState.value.retryingUnansweredIds.isEmpty() }
        assertEquals(
            context.getString(R.string.unanswered_error_network_uncertain),
            vm.uiState.value.unansweredActionErrorMessage,
        )

        // SSE confirmations event reloads
        val getsBeforeSse = unansweredGets.get()
        vm.handleSseEvent(SseEvent.ConfirmationsChanged)
        waitUntil { unansweredGets.get() > getsBeforeSse }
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

    private fun awaitUnansweredNotifications(expectedCount: Int): List<StatusBarNotification> {
        val tags = setOf(
            KoineNotificationHelper.unansweredTag("un-notif-1"),
            KoineNotificationHelper.unansweredTag("un-notif-2"),
        )
        val deadline = SystemClock.elapsedRealtime() + 5_000L
        while (SystemClock.elapsedRealtime() < deadline) {
            val found = notificationManager.activeNotifications.filter { it.tag in tags }
            if (found.size == expectedCount) return found
            SystemClock.sleep(50)
        }
        return notificationManager.activeNotifications.filter { it.tag in tags }
    }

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
        val dir = context.getExternalFilesDir("screenshots") ?: context.filesDir
        dir.mkdirs()
        FileOutputStream(File(dir, filename)).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
    }
}
