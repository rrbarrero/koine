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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KoineHttpClientStarredTest {

    private lateinit var server: MockWebServer
    private lateinit var client: KoineHttpClient

    private class FakeStorage(var session: StoredSession?) : SessionStorage {
        override fun loadSession(): StoredSession? = session
        override fun saveSession(serverUrl: String, cookie: String, username: String) {
            session = StoredSession(serverUrl, cookie, username)
        }
        override fun clearSessionKeepServerUrl() {
            session = null
        }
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
                .setBody("""{"username":"admin","csrf":"csrf-tok","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        val res = client.restoreSession()
        assertTrue(res is ApiResult.Success)
        server.takeRequest()
    }

    @Test
    fun starUnstarListAndContextEndpointsWork() = runTest {
        authenticate()

        // PUT star
        server.enqueue(MockResponse().setResponseCode(204))
        val starRes = client.starMessage("default:reef", "received", "m1")
        assertTrue(starRes is ApiResult.Success)
        val putReq = server.takeRequest()
        assertEquals("PUT", putReq.method)
        assertEquals("/api/v1/admin/messages/default%3Areef/received/m1/star", putReq.path)
        assertEquals("csrf-tok", putReq.getHeader("X-Koine-Csrf"))

        // GET starred list (all)
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """{"limit":500,"messages":[{"id":"m1","peer":"default:reef","direction":"received","from":"default:reef","text":"Saved note","truncated":true,"starred_at":"2026-12-30T10:00:00Z","at":"2026-12-30T09:50:00Z"}]}""",
                ),
        )
        val listRes = client.fetchStarred()
        assertTrue(listRes is ApiResult.Success)
        val list = (listRes as ApiResult.Success).value
        assertEquals(500, list.limit)
        assertEquals(1, list.messages.size)
        assertTrue(list.messages[0].isStarred)
        assertTrue(list.messages[0].truncated)
        assertEquals("/api/v1/admin/starred", server.takeRequest().path)

        // GET starred list (chat-scoped)
        server.enqueue(MockResponse().setResponseCode(200).setBody("""{"limit":500,"messages":[]}"""))
        val scopedRes = client.fetchStarred("group", "default:dev")
        assertTrue(scopedRes is ApiResult.Success)
        assertEquals("/api/v1/admin/starred?kind=group&id=default%3Adev", server.takeRequest().path)

        // GET context
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """{"attachments":true,"more_before":true,"more_after":true,"messages":[{"id":"m1","peer":"default:reef","direction":"received","text":"Saved note","gap_before":true,"starred_at":"2026-12-30T10:00:00Z"}]}""",
                ),
        )
        val ctxRes = client.fetchMessageContext("default:reef", "received", "m1")
        assertTrue(ctxRes is ApiResult.Success)
        val ctx = (ctxRes as ApiResult.Success).value
        assertTrue(ctx.moreBefore)
        assertTrue(ctx.moreAfter)
        assertTrue(ctx.messages[0].gapBefore)
        assertEquals("/api/v1/admin/messages/default%3Areef/received/m1/context", server.takeRequest().path)

        // DELETE star
        server.enqueue(MockResponse().setResponseCode(204))
        val unstarRes = client.unstarMessage("default:reef", "received", "m1")
        assertTrue(unstarRes is ApiResult.Success)
        val delReq = server.takeRequest()
        assertEquals("DELETE", delReq.method)
        assertEquals("/api/v1/admin/messages/default%3Areef/received/m1/star", delReq.path)
    }

    @Test
    fun mapsNotFoundAndLimitConflictErrors() = runTest {
        authenticate()

        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"the message is not kept"}"""))
        val notFound = client.starMessage("default:reef", "received", "gone")
        assertTrue(notFound is ApiResult.Failure && notFound.error is ApiError.NotFound)

        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"at most 500 starred messages"}"""))
        val conflict = client.starMessage("default:reef", "received", "m501")
        assertTrue(conflict is ApiResult.Failure && conflict.error is ApiError.Conflict)

        // SSE starred event parsing
        val parsed = SseEventParser.parse(
            "starred",
            """{"peer":"default:reef","direction":"received","id":"m1","group":null,"starred_at":"2026-12-30T10:00:00Z"}""",
        )
        assertTrue(parsed is SseEvent.StarredChanged)
        val ev = (parsed as SseEvent.StarredChanged).change
        assertFalse(ev.reload)
        assertEquals("m1", ev.id)
        assertEquals("2026-12-30T10:00:00Z", ev.starredAt)

        val reload = SseEventParser.parse("starred", """{"reload":true}""")
        assertTrue(reload is SseEvent.StarredChanged && reload.change.reload)
    }
}
