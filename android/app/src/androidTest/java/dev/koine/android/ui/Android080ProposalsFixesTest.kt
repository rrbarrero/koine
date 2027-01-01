package dev.koine.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.theme.KoineTheme
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/**
 * Tests for the 0.8.0 Commit 1 fixes:
 * - Out-of-order proposal loads only apply the latest request.
 * - SSE reconnect re-fetches proposals even after an earlier 404.
 * - Exiting history view in ChatThreadScreen scrolls to bottom even if totalItems did not increase.
 */
class Android080ProposalsFixesTest {

    @get:Rule
    val composeRule = createComposeRule()

    private fun createViewModel(
        handler: (method: String, path: String) -> Pair<Int, String>,
    ): AppViewModel {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val (code, body) = handler(req.method, req.url.encodedPath)
                Response.Builder()
                    .request(req)
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message("OK")
                    .body(body.toResponseBody(jsonType))
                    .build()
            }
            .build()
        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "sess1", "admin")
            private var lastUrl = baseUrl
            override fun saveLastServerUrl(serverUrl: String) { lastUrl = serverUrl }
            override fun loadLastServerUrl(): String = lastUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
                lastUrl = serverUrl
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val httpClient = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = fakeOkHttp,
        )
        val sseClient = KoineSseClient(httpClient.sseClient)
        val biometricStore = BiometricDeviceStore(app)
        return AppViewModel(
            application = app,
            httpClient = httpClient,
            sseClient = sseClient,
            biometricStore = biometricStore,
            autoRestoreSession = true,
        )
    }

    private suspend fun waitUntil(timeoutMs: Long = 5_000L, predicate: () -> Boolean) {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            if (predicate()) return
            delay(30)
        }
        assertTrue("Condition not met within ${timeoutMs}ms", predicate())
    }

    /** Its alert can only offer the terminal if the launchers are known, with no chat opened before. */
    @Test
    fun aStuckAgentBringsTheLaunchers() = runBlocking {
        val vm = createViewModel { _, path ->
            when (path) {
                "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                "/api/v1/admin/approvals", "/api/v1/admin/groups", "/api/v1/admin/agents" -> 200 to "[]"
                "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                "/api/v1/admin/waiting" -> 200 to
                    """{"waiting":[{"agent":"team:m-1","id":"w1","kind":"stopped","since":"2027-01-01T09:00:00Z"}]}"""
                "/api/v1/admin/launchers" -> 200 to """[{"id":"team:l-box","host":"box","terminal":"view"}]"""
                else -> 404 to "{}"
            }
        }
        waitUntil { vm.uiState.value.launchers.map { it.id } == listOf("team:l-box") }
    }

    @Test
    fun outOfOrderProposalLoadsKeepOnlyLatestResponse() = runBlocking {
        val calls = AtomicInteger(0)
        val firstRequestStarted = CountDownLatch(1)
        val releaseFirstRequest = CountDownLatch(1)

        val vm = createViewModel { _, path ->
            when (path) {
                "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                "/api/v1/admin/approvals" -> 200 to "[]"
                "/api/v1/admin/groups" -> 200 to "[]"
                "/api/v1/admin/agents" -> 200 to "[]"
                "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                "/api/v1/admin/proposals" -> {
                    when (calls.incrementAndGet()) {
                        // Initial load on enterAuthenticated
                        1 -> 200 to """{"open":[],"decided":[],"roles":[]}"""
                        // Slow older refresh
                        2 -> {
                            firstRequestStarted.countDown()
                            releaseFirstRequest.await(5, TimeUnit.SECONDS)
                            200 to """{"open":[{"id":"pr-stale","agent":"team:m-ann","state":"open","reason":"stale","items":[],"created_at":"2026-12-30T10:00:00Z","version":"v1"}],"decided":[],"roles":[]}"""
                        }
                        // Fast newer refresh
                        else -> 200 to """{"open":[{"id":"pr-fresh","agent":"team:m-ann","state":"open","reason":"fresh","items":[],"created_at":"2026-12-30T10:01:00Z","version":"v2"}],"decided":[],"roles":[]}"""
                    }
                }
                else -> 200 to "{}"
            }
        }

        waitUntil { vm.uiState.value.session != null && calls.get() >= 1 }

        // Kick off slow load #2
        vm.refreshProposals()
        assertTrue(firstRequestStarted.await(5, TimeUnit.SECONDS))

        // Kick off fast load #3 while #2 is still in flight
        vm.refreshProposals()
        waitUntil { vm.uiState.value.proposalsOverview?.open?.map { it.id } == listOf("pr-fresh") }

        // Release slow load #2 and verify it does NOT overwrite #3
        releaseFirstRequest.countDown()
        delay(200)
        assertEquals(listOf("pr-fresh"), vm.uiState.value.proposalsOverview?.open?.map { it.id })
    }

    @Test
    fun sseReconnectRefetchesProposalsAfterEarlier404() = runBlocking {
        val calls = AtomicInteger(0)
        val vm = createViewModel { _, path ->
            when (path) {
                "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                "/api/v1/admin/approvals" -> 200 to "[]"
                "/api/v1/admin/groups" -> 200 to "[]"
                "/api/v1/admin/agents" -> 200 to "[]"
                "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                "/api/v1/admin/proposals" -> {
                    if (calls.incrementAndGet() == 1) {
                        404 to """{"error":"not found"}"""
                    } else {
                        200 to """{"open":[{"id":"pr-after-upgrade","agent":"team:m-ann","state":"open","reason":"new","items":[],"created_at":"2026-12-30T10:00:00Z","version":"v1"}],"decided":[],"roles":[]}"""
                    }
                }
                else -> 200 to "{}"
            }
        }

        waitUntil { !vm.uiState.value.proposalsSupported && calls.get() >= 1 }
        assertFalse(vm.uiState.value.proposalsSupported)

        // Simulate SSE reconnect after koined upgrade
        vm.handleSseEvent(SseEvent.Connected)
        waitUntil { vm.uiState.value.proposalsSupported }
        assertEquals(listOf("pr-after-upgrade"), vm.uiState.value.proposalsOverview?.open?.map { it.id })
    }

    @Test
    fun exitingHistoryViewScrollsToBottomEvenWhenTotalItemsDoesNotIncrease() {
        val historyMessages = (1..30).map { i ->
            ChatMessage(
                id = "h-$i",
                peer = "default:m-ann",
                direction = "received",
                from = "default:m-ann",
                text = "History message number $i with enough text to fill rows",
                at = "2026-12-01T10:${"%02d".format(i)}:00Z",
            )
        }
        // Fewer items than history (25 < 30), so totalItems does NOT increase on exit.
        val latestMessages = (1..25).map { i ->
            ChatMessage(
                id = "l-$i",
                peer = "default:m-ann",
                direction = "received",
                from = "default:m-ann",
                text = "Latest message number $i with enough text to fill rows",
                at = "2026-12-30T10:${"%02d".format(i)}:00Z",
            )
        }

        var currentMessages by mutableStateOf(historyMessages)
        var isHistoryView by mutableStateOf(true)
        var highlightedKey by mutableStateOf<String?>(StarredLogic.messageKey(historyMessages.first()))

        composeRule.setContent {
            KoineTheme {
                ChatThreadScreen(
                    target = ChatTarget.Agent("default:m-ann"),
                    title = "m-ann",
                    subtitle = "",
                    isOnline = true,
                    group = null,
                    cards = emptyMap(),
                    messages = currentMessages,
                    failedMessages = emptyList(),
                    isLoading = false,
                    isSending = false,
                    attachmentsEnabled = false,
                    draftText = "",
                    pendingAttachments = emptyList(),
                    errorMessage = null,
                    isHistoryView = isHistoryView,
                    moreBefore = false,
                    moreAfter = true,
                    isLoadingContext = false,
                    highlightedMessageKey = highlightedKey,
                    onBack = {},
                    onRefresh = {},
                    onDraftChange = {},
                    onPickAttachment = {},
                    onRemoveAttachment = {},
                    onSend = {},
                    onRetryFailed = {},
                    onDiscardFailed = {},
                    onDownloadAttachment = {},
                    onOpenGroupDetail = {},
                    onToggleStarMessage = {},
                    onReturnToLatest = {},
                )
            }
        }

        // Start in history view at the top (h-1)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("History message number 1 with enough text to fill rows").assertIsDisplayed()

        // Exit history view into latest messages (fewer total items: 25 < 30)
        composeRule.runOnIdle {
            isHistoryView = false
            highlightedKey = null
            currentMessages = latestMessages
        }
        composeRule.waitForIdle()

        // Bottom-most latest message (l-25) must be visible immediately!
        composeRule.onNodeWithText("Latest message number 25 with enough text to fill rows").assertIsDisplayed()
    }
}
