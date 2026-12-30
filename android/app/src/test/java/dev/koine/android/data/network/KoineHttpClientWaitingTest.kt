package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KoineHttpClientWaitingTest {

    private lateinit var server: MockWebServer
    private lateinit var client: KoineHttpClient

    private class FakeStorage(var session: StoredSession?) : SessionStorage {
        override fun loadSession(): StoredSession? = session
        override fun saveSession(serverUrl: String, cookie: String, username: String) {
            session = StoredSession(serverUrl, cookie, username)
        }
        override fun clearSessionKeepServerUrl() { session = null }
        override fun loadLastServerUrl(): String = session?.serverUrl.orEmpty()
        override fun saveLastServerUrl(serverUrl: String) = Unit
    }

    @Before
    fun setUp() {
        server = MockWebServer()
        server.start()
        val baseUrl = server.url("").toString().trimEnd('/')
        client = KoineHttpClient(FakeStorage(StoredSession(baseUrl, "cookie123", "admin")))
    }

    @After
    fun tearDown() {
        server.shutdown()
    }

    private suspend fun authenticate() {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        assertTrue(client.restoreSession() is ApiResult.Success)
        server.takeRequest()
    }

    @Test
    fun fetchWaitingParsesUnreadTerminalAndUnknownKinds() = runTest {
        authenticate()
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """
                    {
                      "waiting": [
                        {
                          "agent": "team:m-ann",
                          "id": "w-1",
                          "kind": "unread",
                          "since": "2026-12-30T08:00:00Z",
                          "tool": null,
                          "command": null,
                          "count": 3
                        },
                        {
                          "agent": "team:m-bob",
                          "id": "w-2",
                          "kind": "terminal",
                          "since": "2026-12-30T08:30:00Z",
                          "tool": "run_command",
                          "command": "npm test",
                          "count": 0
                        },
                        {
                          "agent": "team:m-cid",
                          "id": "w-3",
                          "kind": "future_kind",
                          "since": "2026-12-30T09:00:00Z"
                        }
                      ]
                    }
                    """.trimIndent(),
                ),
        )

        val res = client.fetchWaiting()
        assertTrue(res is ApiResult.Success)
        val list = (res as ApiResult.Success).value.waiting
        assertEquals(3, list.size)
        assertEquals("unread", list[0].kind)
        assertEquals(3, list[0].count)
        assertNull(list[0].command)
        assertEquals("terminal", list[1].kind)
        assertEquals("run_command", list[1].tool)
        assertEquals("npm test", list[1].command)
        assertEquals("future_kind", list[2].kind)
    }

    @Test
    fun fetchWaitingReturnsNotFoundOnOlderKoined() = runTest {
        authenticate()
        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"not found"}"""))
        val res = client.fetchWaiting()
        assertTrue(res is ApiResult.Failure && res.error is ApiError.NotFound)
    }

    @Test
    fun parsesWaitingSseEventAsReloadSignal() {
        assertTrue(SseEventParser.parse("waiting", "changed") is SseEvent.WaitingChanged)
    }

    @Test
    fun fetchWaitingDefaultsQuietAndApprovedToFalseAndParsesTrueWhenPresent() = runTest {
        authenticate()
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """
                    {
                      "waiting": [
                        {"agent":"team:m-ann","id":"w-old","kind":"unread","since":"2026-12-30T08:00:00Z","count":1},
                        {"agent":"team:m-bob","id":"w-quiet","kind":"terminal","since":"2026-12-30T08:10:00Z","quiet":true,"approved":false},
                        {"agent":"team:m-cid","id":"w-approved","kind":"terminal","since":"2026-12-30T08:20:00Z","quiet":false,"approved":true}
                      ]
                    }
                    """.trimIndent(),
                ),
        )

        val res = client.fetchWaiting()
        assertTrue(res is ApiResult.Success)
        val list = (res as ApiResult.Success).value.waiting
        assertEquals(3, list.size)
        assertEquals(false, list[0].quiet)
        assertEquals(false, list[0].approved)
        assertEquals(true, list[1].quiet)
        assertEquals(false, list[1].approved)
        assertEquals(false, list[2].quiet)
        assertEquals(true, list[2].approved)
    }
}
