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

class KoineHttpClientGroupsTest {

    private lateinit var server: MockWebServer
    private lateinit var storage: InMemorySessionStorage
    private lateinit var client: KoineHttpClient

    @Before
    fun setUp() = runTest {
        server = MockWebServer()
        server.start()
        val baseUrl = server.url("").toString().trimEnd('/')
        storage = InMemorySessionStorage(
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
        val restored = client.restoreSession()
        assertTrue(restored is ApiResult.Success)
        server.takeRequest()
    }

    @After
    fun tearDown() {
        server.shutdown()
    }

    @Test
    fun `fetchNamespaces parses namespace records`() = runTest {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""[{"name":"default","description":"Main","enabled_agents":3},{"name":"ops","description":"Ops","enabled_agents":1}]"""),
        )

        val result = client.fetchNamespaces()
        assertTrue(result is ApiResult.Success)
        val list = (result as ApiResult.Success).value
        assertEquals(2, list.size)
        assertEquals("default", list[0].name)
        assertEquals(3, list[0].enabledAgents)
        assertEquals("ops", list[1].name)

        val req = server.takeRequest()
        assertEquals("GET", req.method)
        assertEquals("/api/v1/admin/namespaces", req.path)
    }

    @Test
    fun `createGroup sends CSRF, retries on 403, and maps 409 conflict`() = runTest {
        // First attempt returns 403 -> refresh session -> retry 201
        server.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"bad csrf"}"""))
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-2","expires_at":"2026-12-29T00:00:00Z"}"""),
        )
        server.enqueue(MockResponse().setResponseCode(201))

        val created = client.createGroup("default", "mobile-team", "Android app")
        assertTrue(created is ApiResult.Success)

        val req1 = server.takeRequest()
        assertEquals("POST", req1.method)
        assertEquals("/api/v1/admin/groups", req1.path)
        assertEquals("csrf-1", req1.getHeader("x-koine-csrf"))
        server.takeRequest() // GET /api/v1/auth/session
        val req2 = server.takeRequest()
        assertEquals("csrf-2", req2.getHeader("x-koine-csrf"))

        // Duplicate returns 409
        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"group exists"}"""))
        val conflict = client.createGroup("default", "mobile-team", "")
        assertTrue(conflict is ApiResult.Failure && conflict.error is ApiError.Conflict)
    }

    @Test
    fun `add, remove member and deleteGroup encode path segments and handle 404`() = runTest {
        server.enqueue(MockResponse().setResponseCode(204))
        val addRes = client.addGroupMember("default:mobile-team", "mac-claude")
        assertTrue(addRes is ApiResult.Success)
        val addReq = server.takeRequest()
        assertEquals("PUT", addReq.method)
        assertEquals("/api/v1/admin/groups/default%3Amobile-team/members/mac-claude", addReq.path)

        server.enqueue(MockResponse().setResponseCode(204))
        val remRes = client.removeGroupMember("default:mobile-team", "mac-claude")
        assertTrue(remRes is ApiResult.Success)
        val remReq = server.takeRequest()
        assertEquals("DELETE", remReq.method)
        assertEquals("/api/v1/admin/groups/default%3Amobile-team/members/mac-claude", remReq.path)

        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"not found"}"""))
        val delRes = client.deleteGroup("default:mobile-team")
        assertTrue(delRes is ApiResult.Failure && delRes.error is ApiError.NotFound)
        val delReq = server.takeRequest()
        assertEquals("DELETE", delReq.method)
        assertEquals("/api/v1/admin/groups/default%3Amobile-team", delReq.path)
    }

    private class InMemorySessionStorage(
        private var stored: StoredSession?,
    ) : SessionStorage {
        private var lastUrl: String = stored?.serverUrl.orEmpty()
        override fun saveLastServerUrl(url: String) { lastUrl = url }
        override fun loadLastServerUrl(): String = lastUrl
        override fun saveSession(serverUrl: String, cookie: String, username: String) {
            stored = StoredSession(serverUrl, cookie, username)
            lastUrl = serverUrl
        }
        override fun loadSession(): StoredSession? = stored
        override fun clearSessionKeepServerUrl() { stored = null }
    }
}
