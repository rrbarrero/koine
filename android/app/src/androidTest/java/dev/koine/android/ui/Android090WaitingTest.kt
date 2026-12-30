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
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.agents.AgentsScreen
import dev.koine.android.ui.approvals.ApprovalsScreen
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.theme.KoineTheme
import java.io.File
import java.io.FileOutputStream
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
 * Instrumented tests and screenshots for Android 0.9.0 Waiting-agent alerts.
 * All data is invented (team:m-ann, team:m-bob, Workstation).
 */
class Android090WaitingTest {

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
            watches = listOf("unread"),
        ),
        "team:m-bob" to AgentCard(
            id = "m-bob",
            namespace = "team",
            alias = "Bob",
            kind = "codex",
            host = "box-1",
            cwd = "/workspace/ops",
            online = false,
            watches = emptyList(),
        ),
    )

    private val sampleHostLabels = mapOf("box-1" to "Workstation")

    private val sampleWaiting = listOf(
        WaitingAlert(
            agent = "team:m-bob",
            id = "w-unread-1",
            kind = "unread",
            since = "2026-12-30T08:15:00Z",
            count = 3,
        ),
        WaitingAlert(
            agent = "team:m-ann",
            id = "w-term-2",
            kind = "terminal",
            since = "2026-12-30T09:40:00Z",
            tool = "run_command",
            command = "cargo test --workspace",
        ),
    )

    @After
    fun tearDown() {
        KoineNotificationHelper.cancelWaitingNotification(context, "w-notif-1")
        KoineNotificationHelper.cancelWaitingNotification(context, "w-notif-2")
    }

    @Test
    fun waitingNotificationIsHighPriorityPrivateWithoutCommandAndCancelsOnResolve() {
        val secretCmd = "SECRET_CMD_NEVER_IN_NOTIFICATION"
        val w1 = WaitingAlert(
            agent = "team:m-ann",
            id = "w-notif-1",
            kind = "terminal",
            since = "2026-12-30T09:00:00Z",
            tool = "bash",
            command = secretCmd,
        )
        val w2 = WaitingAlert(
            agent = "team:m-bob",
            id = "w-notif-2",
            kind = "unread",
            since = "2026-12-30T09:05:00Z",
            count = 2,
        )

        KoineNotificationHelper.showWaitingNotification(context, w1)
        KoineNotificationHelper.showWaitingNotification(context, w2)

        val posted = awaitWaitingNotifications(expectedCount = 2)
        assertEquals(2, posted.size)

        val channel = notificationManager.getNotificationChannel(KoineNotificationHelper.CHANNEL_WAITING)
        assertNotNull(channel)
        assertEquals(NotificationManager.IMPORTANCE_HIGH, channel.importance)

        val n1 = posted.first { it.tag == KoineNotificationHelper.waitingTag("w-notif-1") }.notification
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

        // Resolving w-notif-1 removes only its notification
        KoineNotificationHelper.cancelWaitingNotification(context, "w-notif-1")
        val remaining = awaitWaitingNotifications(expectedCount = 1)
        assertEquals(listOf(KoineNotificationHelper.waitingTag("w-notif-2")), remaining.map { it.tag })
    }

    @Test
    fun agentsScreenShowsOfflineWaitingAgentEvenWhenOfflineHiddenAndOpensChat() {
        var openedTarget: ChatTarget? = null

        composeRule.setContent {
            KoineTheme {
                AgentsScreen(
                    cards = sampleCards,
                    adminAgents = listOf(
                        AdminAgentRecord(id = "team:m-ann", namespace = "team", agentId = "m-ann", machine = "box-1"),
                        AdminAgentRecord(id = "team:m-bob", namespace = "team", agentId = "m-bob", machine = "box-1"),
                    ),
                    hostLabels = sampleHostLabels,
                    approvals = emptyList(),
                    waitingAlerts = sampleWaiting,
                    waitingSupported = true,
                    showOfflineAgents = false,
                    onRefresh = {},
                    onOpenChat = { openedTarget = it },
                    onOpenApprovals = {},
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }

        composeRule.waitForIdle()
        // Bob is offline, yet MUST appear because he has a waiting alert!
        composeRule.onNodeWithTag("waiting_alert_w-unread-1").assertIsDisplayed()
        composeRule.onAllNodesWithText("Workstation", substring = true).onFirst().assertIsDisplayed()
        saveScreenshot("090_waiting_agents.png")

        // Tapping waiting alert opens Bob's chat
        composeRule.onNodeWithTag("waiting_open_chat_w-unread-1").performClick()
        assertEquals(ChatTarget.Agent("team:m-bob"), openedTarget)
    }

    @Test
    fun chatHeaderShowsWaitingAlertWithMachineHint() {
        composeRule.setContent {
            KoineTheme {
                ChatThreadScreen(
                    target = ChatTarget.Agent("team:m-ann"),
                    title = "Ann",
                    subtitle = "Online · Workstation",
                    isOnline = true,
                    group = null,
                    cards = sampleCards,
                    messages = listOf(
                        ChatMessage(
                            id = "m-1",
                            peer = "team:m-ann",
                            direction = "sent",
                            text = "Please run the test suite",
                            at = "2026-12-30T09:35:00Z",
                        ),
                    ),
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
                    waitingAlerts = sampleWaiting,
                    hostLabels = sampleHostLabels,
                )
            }
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithTag("waiting_alert_w-term-2").assertIsDisplayed()
        composeRule.onNodeWithText("cargo test --workspace", substring = true).assertIsDisplayed()
        saveScreenshot("090_waiting_chat_header.png")
    }

    @Test
    fun approvalsScreenShowsWaitingSectionAndOpensChatAndHidesWhenEmpty() {
        var openedTarget: ChatTarget? = null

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
                    waitingAlerts = sampleWaiting,
                    onOpenChat = { openedTarget = it },
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithTag("approvals_waiting_header").assertIsDisplayed()
        composeRule.onNodeWithTag("waiting_alert_w-unread-1").assertIsDisplayed()
        composeRule.onNodeWithTag("waiting_alert_w-term-2").assertIsDisplayed()
        saveScreenshot("090_waiting_approvals.png")

        composeRule.onNodeWithTag("waiting_open_chat_w-term-2").performClick()
        assertEquals(ChatTarget.Agent("team:m-ann"), openedTarget)
    }

    @Test
    fun quietAlertHiddenInAgentsNotCountedInApprovalsHeaderAndApprovedShowsReaskText() {
        val quietAlert = WaitingAlert(
            agent = "team:m-ann",
            id = "w-quiet-1",
            kind = "terminal",
            since = "2026-12-30T09:10:00Z",
            command = "cargo build --release",
            quiet = true,
        )
        val approvedAlert = WaitingAlert(
            agent = "team:m-bob",
            id = "w-approved-1",
            kind = "terminal",
            since = "2026-12-30T09:20:00Z",
            approved = true,
        )

        // 1. AgentsScreen: quiet alert MUST NOT appear on Ann's row; approved alert DOES appear on Bob's row
        composeRule.setContent {
            KoineTheme {
                AgentsScreen(
                    cards = sampleCards,
                    adminAgents = listOf(
                        AdminAgentRecord(id = "team:m-ann", namespace = "team", agentId = "m-ann", machine = "box-1"),
                        AdminAgentRecord(id = "team:m-bob", namespace = "team", agentId = "m-bob", machine = "box-1"),
                    ),
                    hostLabels = sampleHostLabels,
                    approvals = emptyList(),
                    waitingAlerts = listOf(quietAlert, approvedAlert),
                    waitingSupported = true,
                    showOfflineAgents = false,
                    onRefresh = {},
                    onOpenChat = {},
                    onOpenApprovals = {},
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("waiting_alert_w-quiet-1").assertDoesNotExist()
        composeRule.onNodeWithTag("waiting_alert_w-approved-1").assertIsDisplayed()
        composeRule.onNodeWithText("approved", substring = true, ignoreCase = true).assertIsDisplayed()
    }

    @Test
    fun quietAlertShowsInApprovalsWithoutCountingInMayBeWaitingHeader() {
        val quietAlert = WaitingAlert(
            agent = "team:m-ann",
            id = "w-quiet-only",
            kind = "terminal",
            since = "2026-12-30T09:10:00Z",
            command = "cargo build --release",
            quiet = true,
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
                    waitingAlerts = listOf(quietAlert),
                    onOpenChat = {},
                    modifier = Modifier.statusBarsPadding(),
                )
            }
        }
        composeRule.waitForIdle()
        // No "May be waiting (N)" header when only quiet entries exist
        composeRule.onNodeWithTag("approvals_waiting_header").assertDoesNotExist()
        // Quiet card IS shown in Approvals with softer wording
        composeRule.onNodeWithTag("waiting_alert_w-quiet-only").assertIsDisplayed()
        composeRule.onNodeWithText("Busy since", substring = true).assertIsDisplayed()
    }

    @Test
    fun olderKoined404HidesWaitingSilentlyAndSseReconnectActivatesAfterUpgrade() = runBlocking {
        val calls = AtomicInteger(0)
        val app = context.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                val (code, body) = when (path) {
                    "/api/v1/auth/session" -> 200 to
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                    "/api/v1/admin/waiting" -> {
                        if (calls.incrementAndGet() == 1) {
                            404 to """{"error":"not found"}"""
                        } else {
                            200 to """{"waiting":[{"agent":"team:m-ann","id":"w-live","kind":"unread","since":"2026-12-30T10:00:00Z","count":1}]}"""
                        }
                    }
                    "/api/v1/admin/proposals" -> 200 to """{"open":[],"decided":[],"roles":[]}"""
                    "/api/v1/admin/approvals", "/api/v1/admin/groups", "/api/v1/admin/agents" -> 200 to "[]"
                    "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                    else -> 200 to "{}"
                }
                Response.Builder()
                    .request(req)
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message(if (code in 200..299) "OK" else "Error")
                    .body(body.toResponseBody(jsonType))
                    .build()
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

        waitUntil { vm.uiState.value.session != null && calls.get() >= 1 }
        assertFalse(vm.uiState.value.waitingSupported)
        assertTrue(vm.uiState.value.waitingAlerts.isEmpty())
        assertEquals(null, vm.uiState.value.errorMessage)

        vm.handleSseEvent(SseEvent.Connected)
        waitUntil { vm.uiState.value.waitingSupported && vm.uiState.value.waitingAlerts.size == 1 }
        assertEquals("w-live", vm.uiState.value.waitingAlerts.single().id)
    }

    private fun awaitWaitingNotifications(expectedCount: Int): List<StatusBarNotification> {
        val tags = setOf(
            KoineNotificationHelper.waitingTag("w-notif-1"),
            KoineNotificationHelper.waitingTag("w-notif-2"),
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
