package dev.koine.android.ui

import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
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
import org.junit.Test
import java.util.concurrent.atomic.AtomicInteger

/**
 * Regression tests for history-view stability in AppViewModel:
 * - SSE reconnect in history view does not overwrite old messages with live ones; it only resyncs stars.
 * - Refresh button in history view exits history view and loads the latest messages.
 * - Sending a message from history view (1:1 or group) exits history view and loads the latest thread.
 */
class Android070HistoryViewModelTest {

    private fun createViewModel(
        handler: (method: String, path: String, query: String?) -> Pair<Int, String>,
    ): AppViewModel {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val (code, body) = handler(req.method, req.url.encodedPath, req.url.query)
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

    @Test
    fun sseReconnectKeepsHistoryViewAndResyncsStarsAndRefreshReturnsToLatest() = runBlocking {
        val liveConversationGets = AtomicInteger(0)
        val vm = createViewModel { method, path, query ->
            when {
                path == "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                path == "/api/v1/admin/approvals" -> 200 to "[]"
                path == "/api/v1/admin/groups" -> 200 to "[]"
                path == "/api/v1/admin/agents" -> 200 to "[]"
                path == "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                path == "/api/v1/admin/messages/default%3Areef/received/old-1/context" -> 200 to
                    """{"attachments":false,"more_before":true,"more_after":true,"messages":[{"id":"old-1","peer":"default:reef","direction":"received","from":"default:reef","text":"Old message","at":"2026-12-01T10:00:00Z","starred_at":"2026-12-01T10:05:00Z"},{"id":"old-2","peer":"default:reef","direction":"received","from":"default:reef","text":"Old follow-up","at":"2026-12-01T10:01:00Z"}]}"""
                path == "/api/v1/admin/starred" && query != null -> 200 to
                    """{"limit":500,"messages":[{"id":"old-2","peer":"default:reef","direction":"received","from":"default:reef","text":"Old follow-up","at":"2026-12-01T10:01:00Z","starred_at":"2026-12-30T10:00:00Z"}]}"""
                path == "/api/v1/admin/conversations/default%3Areef" && method == "GET" -> {
                    liveConversationGets.incrementAndGet()
                    200 to """{"attachments":false,"messages":[{"id":"live-99","peer":"default:reef","direction":"received","from":"default:reef","text":"Latest message","at":"2026-12-30T10:00:00Z"}]}"""
                }
                path.endsWith("/read") -> 204 to ""
                else -> 200 to "{}"
            }
        }

        waitUntil { vm.uiState.value.session != null }

        // Open old starred message in history view
        vm.openStarredMessageInChat(
            ChatMessage(id = "old-1", peer = "default:reef", direction = "received", text = "Old message"),
        )
        waitUntil { vm.uiState.value.threadIsHistoryView && vm.uiState.value.threadMessages.size == 2 }
        assertEquals(listOf("old-1", "old-2"), vm.uiState.value.threadMessages.map { it.id })
        assertEquals(0, liveConversationGets.get())

        // Simulate SSE reconnect: must NOT overwrite history with live-99, must resync stars!
        vm.handleSseEvent(SseEvent.Connected)
        waitUntil { vm.uiState.value.threadMessages.find { it.id == "old-2" }?.isStarred == true }
        assertTrue(vm.uiState.value.threadIsHistoryView)
        assertEquals(listOf("old-1", "old-2"), vm.uiState.value.threadMessages.map { it.id })
        assertFalse(vm.uiState.value.threadMessages.first { it.id == "old-1" }.isStarred)
        assertEquals(0, liveConversationGets.get())

        // Refresh button in history view exits history view and loads latest messages
        vm.refreshOpenChat()
        waitUntil { !vm.uiState.value.threadIsHistoryView && vm.uiState.value.threadMessages.map { it.id } == listOf("live-99") }
        assertEquals(1, liveConversationGets.get())
    }

    @Test
    fun sendingFromHistoryViewReturnsToLatestThreadForAgentAndGroup() = runBlocking {
        val vm = createViewModel { method, path, _ ->
            when {
                path == "/api/v1/auth/session" -> 200 to
                    """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                path == "/api/v1/admin/approvals" -> 200 to "[]"
                path == "/api/v1/admin/groups" -> 200 to
                    """[{"id":"default:dev","namespace":"default","name":"dev","members":["reef"]}]"""
                path == "/api/v1/admin/agents" -> 200 to "[]"
                path == "/api/v1/admin/conversations" -> 200 to """{"agents":[],"groups":[],"favorites":[]}"""
                path == "/api/v1/admin/messages/default%3Areef/received/old-1/context" -> 200 to
                    """{"attachments":false,"more_before":false,"more_after":true,"messages":[{"id":"old-1","peer":"default:reef","direction":"received","text":"Old agent msg","at":"2026-12-01T10:00:00Z"}]}"""
                path == "/api/v1/admin/conversations/default%3Areef" && method == "POST" -> 201 to
                    """{"id":"sent-1","peer":"default:reef","direction":"sent","text":"New reply","at":"2026-12-30T10:01:00Z"}"""
                path == "/api/v1/admin/conversations/default%3Areef" && method == "GET" -> 200 to
                    """{"attachments":false,"messages":[{"id":"live-99","peer":"default:reef","direction":"received","text":"Latest","at":"2026-12-30T10:00:00Z"},{"id":"sent-1","peer":"default:reef","direction":"sent","text":"New reply","at":"2026-12-30T10:01:00Z"}]}"""
                path == "/api/v1/admin/messages/default%3Areef/received/g-old-1/context" -> 200 to
                    """{"attachments":false,"more_before":false,"more_after":true,"messages":[{"id":"g-old-1","peer":"default:reef","group":"dev","direction":"received","text":"Old group msg","at":"2026-12-01T10:00:00Z"}]}"""
                path == "/api/v1/admin/groups/default%3Adev/messages" && method == "POST" -> 201 to
                    """{"message_id":"g-sent-1","sent":[{"id":"g-sent-1","peer":"default:reef","group":"dev","direction":"sent","text":"New group reply","at":"2026-12-30T10:02:00Z"}],"offline":[]}"""
                path == "/api/v1/admin/groups/default%3Adev/conversation" && method == "GET" -> 200 to
                    """{"attachments":false,"messages":[{"id":"g-live-99","peer":"default:reef","group":"dev","direction":"received","text":"Latest group","at":"2026-12-30T10:00:00Z"},{"id":"g-sent-1","peer":"default:reef","group":"dev","direction":"sent","text":"New group reply","at":"2026-12-30T10:02:00Z"}]}"""
                path.endsWith("/read") -> 204 to ""
                else -> 200 to "{}"
            }
        }

        waitUntil { vm.uiState.value.session != null }

        // 1. Agent history view -> send -> returns to latest thread (not ["old-1", "sent-1"])
        val agentTarget = ChatTarget.Agent("default:reef")
        vm.openStarredMessageInChat(ChatMessage(id = "old-1", peer = "default:reef", direction = "received"))
        waitUntil { vm.uiState.value.threadIsHistoryView }
        vm.onDraftChange(agentTarget, "New reply")
        vm.sendCurrentMessage()
        waitUntil {
            !vm.uiState.value.threadIsHistoryView &&
                vm.uiState.value.threadMessages.map { it.id } == listOf("live-99", "sent-1")
        }

        // 2. Group history view -> send -> returns to latest group thread (not ["g-old-1", "g-sent-1"])
        val groupTarget = ChatTarget.Group("default:dev", "default", "dev")
        vm.openStarredMessageInChat(ChatMessage(id = "g-old-1", peer = "default:reef", group = "dev", direction = "received"))
        waitUntil { vm.uiState.value.threadIsHistoryView }
        vm.onDraftChange(groupTarget, "New group reply")
        vm.sendCurrentMessage()
        waitUntil {
            !vm.uiState.value.threadIsHistoryView &&
                vm.uiState.value.threadMessages.map { it.id } == listOf("g-live-99", "g-sent-1")
        }
    }
}
