package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.AddNormRequest
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.Norm
import dev.koine.android.data.norms.NormChange
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** Invented data. */
class KoineHttpClientNormsTest {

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
    fun theNormsComeWithTheirLimitsAndAnOlderKoinedHasNone() = runTest {
        authenticate()
        server.enqueue(
            MockResponse().setBody(
                """{"groups":[{"group":"team:web","norms":[{"id":"n1","text":"Avisa","created_at":"2027-01-01T08:00:00Z",
                "confirmed_at":"2027-01-01T08:00:00Z","confirmed_by":"admin","source":null,"from_agent":"team:m-1"}]}],
                "review":["n1"],"max_norms":7,"max_length":111,"stale_days":30}""",
            ),
        )
        val got = (client.fetchNorms() as ApiResult.Success).value
        assertEquals("/api/v1/admin/norms", server.takeRequest().path)
        assertEquals(listOf(7, 111, 30), listOf(got.maxNorms, got.maxLength, got.staleDays))
        assertEquals("team:m-1", got.of("team:web").single().fromAgent)
        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"not found"}"""))
        assertTrue((client.fetchNorms() as ApiResult.Failure).error is ApiError.NotFound)
    }

    @Test
    fun eachChangeUsesItsRoute() = runTest {
        authenticate()
        suspend fun sent(change: NormChange, code: Int, body: String = ""): Pair<String, Norm?> {
            server.enqueue(MockResponse().setResponseCode(code).setBody(body))
            val saved = (client.changeNorms(change) as ApiResult.Success).value
            val request = server.takeRequest()
            assertEquals("csrf1", request.getHeader("x-koine-csrf"))
            return "${request.method} ${request.path} ${request.body.readUtf8()}" to saved
        }
        val (added, saved) = sent(NormChange.Add(AddNormRequest("team:web", "Avisa", replaces = "n0")), 201, """{"id":"n9","text":"Avisa"}""")
        assertTrue(added, added.startsWith("""POST /api/v1/admin/norms {"group":"team:web","text":"Avisa","replaces":"n0""""))
        assertEquals("n9", saved?.id)
        assertEquals("""PUT /api/v1/admin/norms/n1 {"text":"Otra"}""" to null, sent(NormChange.Reword("n1", "Otra"), 204))
        assertEquals("DELETE /api/v1/admin/norms/n1 " to null, sent(NormChange.Delete("n1"), 204))
        assertEquals(
            """POST /api/v1/admin/norms/confirm {"norms":[{"id":"n1","text":"Avisa"}]}""" to null,
            sent(NormChange.Keep(listOf(Norm("n1", "Avisa", confirmedBy = "admin"))), 204),
        )
    }
}
