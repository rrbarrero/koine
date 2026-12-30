package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import java.io.IOException
import kotlinx.coroutines.test.runTest
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KoineHttpClientUnansweredTest {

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

    private suspend fun authenticate(csrf: String = "csrf-1") {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"$csrf","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        assertTrue(client.restoreSession() is ApiResult.Success)
        server.takeRequest()
    }

    @Test
    fun fetchUnansweredParsesAllFields() = runTest {
        authenticate()
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """
                    {
                      "total": 2,
                      "unanswered": [
                        {
                          "id": "un-1",
                          "agent": "team:m-ann",
                          "at": "2026-12-30T09:00:00Z",
                          "expired_at": "2026-12-30T09:05:00Z",
                          "client": "claude",
                          "host": "box-1",
                          "cwd": "/workspace/app",
                          "tool": "run_command",
                          "command": "cargo test",
                          "group": "shell",
                          "not_run": true,
                          "retried_at": "2026-12-30T09:10:00Z",
                          "again": null
                        },
                        {
                          "id": "un-2",
                          "agent": "team:m-bob",
                          "at": "2026-12-30T08:00:00Z",
                          "expired_at": "2026-12-30T08:05:00Z",
                          "client": "codex",
                          "host": "box-1",
                          "cwd": "/workspace/ops",
                          "tool": "write_file",
                          "command": "",
                          "group": "file_write",
                          "not_run": false,
                          "retried_at": null,
                          "again": "ap-new-7"
                        }
                      ]
                    }
                    """.trimIndent(),
                ),
        )

        val res = client.fetchUnanswered()
        assertTrue(res is ApiResult.Success)
        val data = (res as ApiResult.Success).value
        assertEquals(2, data.total)
        assertEquals(2, data.unanswered.size)
        assertTrue(data.unanswered[0].notRun)
        assertEquals("2026-12-30T09:10:00Z", data.unanswered[0].retriedAt)
        assertNull(data.unanswered[0].again)
        assertFalse(data.unanswered[1].notRun)
        assertEquals("", data.unanswered[1].command)
        assertEquals("file_write", data.unanswered[1].group)
        assertEquals("ap-new-7", data.unanswered[1].again)
    }

    @Test
    fun retryAndDismissRetryOnCsrfAndReturn409ErrorMessage() = runTest {
        authenticate("csrf-1")
        // 403 CSRF -> refresh -> 204
        server.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"bad csrf"}"""))
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-2","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        server.enqueue(MockResponse().setResponseCode(204))

        assertTrue(client.retryUnanswered("un-1") is ApiResult.Success)
        val first = server.takeRequest()
        assertEquals("POST", first.method)
        assertEquals("/api/v1/admin/confirmations/unanswered/un-1/retry", first.path)
        server.takeRequest() // session refresh
        val retried = server.takeRequest()
        assertEquals("csrf-2", retried.getHeader("x-koine-csrf"))

        // 409 returns server error message
        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"agent is offline"}"""))
        val conflict = client.retryUnanswered("un-1")
        assertTrue(conflict is ApiResult.Failure && conflict.error is ApiError.Conflict)
        assertEquals("agent is offline", ((conflict as ApiResult.Failure).error as ApiError.Conflict).message)
        server.takeRequest()

        // Dismiss
        server.enqueue(MockResponse().setResponseCode(204))
        assertTrue(client.dismissUnanswered("un-1") is ApiResult.Success)
        val dismissReq = server.takeRequest()
        assertEquals("POST", dismissReq.method)
        assertEquals("/api/v1/admin/confirmations/unanswered/un-1/dismiss", dismissReq.path)
    }

    @Test
    fun retryNeverAutoRetriesOnNetworkFailure() = runTest {
        var attempts = 0
        val fakeClient = OkHttpClient.Builder()
            .addInterceptor(
                Interceptor { chain ->
                    val req = chain.request()
                    if (req.url.encodedPath == "/api/v1/auth/session") {
                        Response.Builder()
                            .request(req)
                            .protocol(Protocol.HTTP_1_1)
                            .code(200)
                            .message("OK")
                            .body(
                                """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-31T00:00:00Z"}"""
                                    .toResponseBody("application/json".toMediaType()),
                            )
                            .build()
                    } else {
                        attempts++
                        throw IOException("connection reset")
                    }
                },
            )
            .build()

        val custom = KoineHttpClient(
            storage = FakeStorage(StoredSession("https://bus.example.com", "cookie", "admin")),
            allowDevLocalhostTls = false,
            customClient = fakeClient,
        )
        assertTrue(custom.restoreSession() is ApiResult.Success)
        val res = custom.retryUnanswered("un-1")
        assertTrue(res is ApiResult.Failure && res.error is ApiError.Network)
        assertEquals(1, attempts)
    }

    @Test
    fun parsesConfirmationsSseEvent() {
        assertTrue(SseEventParser.parse("confirmations", "changed") is SseEvent.ConfirmationsChanged)
    }
}
