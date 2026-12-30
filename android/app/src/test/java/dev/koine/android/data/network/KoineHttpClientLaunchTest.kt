package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KoineHttpClientLaunchTest {

    private lateinit var server: MockWebServer
    private lateinit var storage: LaunchSessionStorage
    private lateinit var client: KoineHttpClient

    @Before
    fun setUp() = runTest {
        server = MockWebServer()
        server.start()
        val baseUrl = server.url("").toString().trimEnd('/')
        storage = LaunchSessionStorage(
            StoredSession(serverUrl = baseUrl, cookie = "sess-cookie", username = "admin"),
        )
        client = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = OkHttpClient(),
        )
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-1","expires_at":"2026-12-29T00:00:00Z"}"""),
        )
        assertTrue(client.restoreSession() is ApiResult.Success)
        server.takeRequest()
    }

    @After
    fun tearDown() {
        server.shutdown()
    }

    @Test
    fun `fetchLaunchers parses launchers and sessions`() = runTest {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """[
                      {
                        "id": "default:cachyos-launcher",
                        "host": "cachyos",
                        "os": "linux",
                        "clients": ["claude", "codex"],
                        "projects": ["/workspace/koine"],
                        "sessions": [{"name":"koine-claude-koine","client":"claude","project":"/workspace/koine","started_at":"2026-12-29T10:00:00Z"}],
                        "terminal": "view"
                      }
                    ]""",
                ),
        )

        val result = client.fetchLaunchers()
        assertTrue(result is ApiResult.Success)
        val launchers = (result as ApiResult.Success).value
        assertEquals(1, launchers.size)
        assertEquals("default:cachyos-launcher", launchers[0].id)
        assertEquals(listOf("claude", "codex"), launchers[0].clients)
        assertEquals(1, launchers[0].sessions.size)
        assertEquals("koine-claude-koine", launchers[0].sessions[0].name)

        val req = server.takeRequest()
        assertEquals("GET", req.method)
        assertEquals("/api/v1/admin/launchers", req.path)
    }

    @Test
    fun `startLauncherSession posts once, handles 201 and 429 Retry-After without automatic retry`() = runTest {
        server.enqueue(
            MockResponse()
                .setResponseCode(201)
                .setBody("""{"id":"msg-42","peer":"default:cachyos-launcher","direction":"sent","text":"Open codex in /workspace/koine","at":"2026-12-29T10:01:00Z"}"""),
        )

        val ok = client.startLauncherSession(
            launcherId = "default:cachyos-launcher",
            client = "codex",
            project = "/workspace/koine",
            firstMessage = "  check status  ",
        )
        assertTrue(ok is ApiResult.Success)
        assertEquals("msg-42", (ok as ApiResult.Success).value.id)

        val req = server.takeRequest()
        assertEquals("POST", req.method)
        assertEquals("/api/v1/admin/launchers/default%3Acachyos-launcher/sessions", req.path)
        assertEquals("csrf-1", req.getHeader("x-koine-csrf"))
        val body = req.body.readUtf8()
        assertTrue(body.contains("\"client\":\"codex\""))
        assertTrue(body.contains("\"project\":\"/workspace/koine\""))
        assertTrue(body.contains("\"first_message\":\"check status\""))

        // 429 with Retry-After must NOT retry automatically
        server.enqueue(
            MockResponse()
                .setResponseCode(429)
                .addHeader("Retry-After", "12")
                .setBody("""{"error":"too many sessions opened; wait a moment"}"""),
        )
        val limited = client.startLauncherSession("default:cachyos-launcher", "codex", "/workspace/koine")
        assertTrue(limited is ApiResult.Failure)
        val err = (limited as ApiResult.Failure).error
        assertTrue(err is ApiError.RateLimited)
        assertEquals(12, (err as ApiError.RateLimited).retryAfterSeconds)
        assertEquals(1, server.requestCount - 2) // exactly 1 POST for the 429
    }
}

private class LaunchSessionStorage(
    private var stored: StoredSession?,
) : SessionStorage {
    private var lastUrl: String = stored?.serverUrl.orEmpty()
    override fun loadSession(): StoredSession? = stored
    override fun saveSession(serverUrl: String, cookie: String, username: String) {
        stored = StoredSession(serverUrl, cookie, username)
        lastUrl = serverUrl
    }
    override fun clearSessionKeepServerUrl() { stored = null }
    override fun loadLastServerUrl(): String = lastUrl
    override fun saveLastServerUrl(serverUrl: String) { lastUrl = serverUrl }
}
