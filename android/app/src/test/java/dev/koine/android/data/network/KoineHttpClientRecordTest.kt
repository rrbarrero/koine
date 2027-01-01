package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.groups.OpenGroupRequest
import dev.koine.android.data.launch.FrequentChange
import dev.koine.android.data.record.ClearRequest
import dev.koine.android.data.record.FixRequest
import dev.koine.android.data.record.LogFile
import dev.koine.android.data.record.RecordFilter
import dev.koine.android.data.record.RecordPeriod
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
class KoineHttpClientRecordTest {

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
    fun theSessionsOpenedMostAndTheirChanges() = runTest {
        authenticate()
        server.enqueue(
            MockResponse().setBody(
                """{"spots":[{"launcher":"team:l-box","host":"box","client":"claude","project":"/w/web","name":"Ann",
                "agent":null,"online":true,"session":{"name":"s1","client":"claude","project":"/w/web","started_at":"2027-01-01T08:00:00Z"},
                "pinned":true,"opened":3,"last_at":"2027-01-01T08:00:00Z"}],"since":null,"counting":false}""",
            ),
        )
        val got = (client.fetchFrequent() as ApiResult.Success).value.spots.single()
        assertEquals("/api/v1/admin/launchers/frequent", server.takeRequest().path)
        assertEquals("s1", got.session?.name)

        server.enqueue(MockResponse().setResponseCode(204))
        assertTrue(client.changeFrequent(FrequentChange("team:l-box", "claude", "/w/web", pinned = false)) is ApiResult.Success)
        val put = server.takeRequest()
        assertEquals("PUT", put.method)
        assertEquals("csrf1", put.getHeader("x-koine-csrf"))
        assertEquals("""{"launcher":"team:l-box","client":"claude","project":"/w/web","pinned":false}""", put.body.readUtf8())

        server.enqueue(MockResponse().setResponseCode(404))
        assertTrue((client.fetchFrequent() as ApiResult.Failure).error is ApiError.NotFound)
    }

    @Test
    fun theFilesOfTheBusAreListedAndDeleted() = runTest {
        authenticate()
        server.enqueue(MockResponse().setBody("""{"files":[{"key":"koine/team/m-1/x/a.txt","name":"a.txt","namespace":"team","from":"m-1","to":null,"group":"web","message_id":"x","size":4,"sent_at":"2027-01-01T08:00:00Z","expires_at":"2027-01-08T08:00:00Z","in_task":true}]}"""))
        val file = (client.fetchBusFiles() as ApiResult.Success).value.files.single()
        assertEquals("/api/v1/admin/attachments", server.takeRequest().path)
        assertEquals("team:m-1", file.sender)
        assertEquals(null, file.recipient)
        assertTrue(file.inTask)

        server.enqueue(MockResponse().setBody("""{"deleted":0,"failed":["koine/team/m-1/x/a.txt"]}"""))
        assertEquals(listOf(file.key), (client.deleteBusFiles(listOf(file.key)) as ApiResult.Success).value.failed)
        val post = server.takeRequest()
        assertEquals("POST /api/v1/admin/attachments/delete HTTP/1.1", post.requestLine)
        assertEquals("csrf1", post.getHeader("x-koine-csrf"))
        assertEquals("""{"keys":["koine/team/m-1/x/a.txt"]}""", post.body.readUtf8())
    }

    @Test
    fun aGroupsOfflineAgentsAreReadAndOpened() = runTest {
        authenticate()
        server.enqueue(MockResponse().setBody("""{"members":2,"offline":[{"agent":"team:m-1","name":"ann","client":"claude","host":"box","project":"/w/web","state":"ready","launcher":"team:l-box"},{"agent":"team:m-2","name":"m-2","client":null,"host":null,"project":null,"state":"unknown"}]}"""))
        val offline = (client.fetchGroupSessions("team:ops") as ApiResult.Success).value.offline
        assertEquals("/api/v1/admin/groups/team%3Aops/sessions", server.takeRequest().path)
        assertEquals(listOf(true, false), offline.map { it.ready })

        server.enqueue(MockResponse().setBody("""{"opened":[{"agent":"team:m-1","launcher":"team:l-box","command":"c-1"}],"failed":[{"agent":"team:m-2","error":"why"}]}"""))
        val done = (client.openGroupSessions("team:ops", OpenGroupRequest(listOf("m-1", "m-2"), "Go on")) as ApiResult.Success).value
        assertEquals("c-1", done.opened.single().command)
        assertEquals("why", done.failed.single().error)
        val post = server.takeRequest()
        assertEquals("POST", post.method)
        assertEquals("csrf1", post.getHeader("x-koine-csrf"))
        assertEquals("""{"agents":["m-1","m-2"],"first_message":"Go on"}""", post.body.readUtf8())
    }

    @Test
    fun picturesAreReadChosenAndGivenBack() = runTest {
        authenticate()
        server.enqueue(MockResponse().setBody("""{"words":{"lamp":"💡"},"chosen":{"team:m-1":"🦊"}}"""))
        val pictures = (client.fetchPictures() as ApiResult.Success).value
        assertEquals("/api/v1/admin/pictures", server.takeRequest().path)
        assertEquals("🦊", pictures.chosen["team:m-1"])

        for ((emoji, body) in listOf("🐼" to """{"emoji":"🐼"}""", null to "{}")) {
            server.enqueue(MockResponse().setResponseCode(204))
            assertTrue(client.setPicture("team:m-1", emoji) is ApiResult.Success)
            val put = server.takeRequest()
            assertEquals("PUT /api/v1/admin/pictures/team%3Am-1 HTTP/1.1", put.requestLine)
            assertEquals("csrf1", put.getHeader("x-koine-csrf"))
            assertEquals(body, put.body.readUtf8())
        }
    }

    @Test
    fun aSleepingSessionIsWoken() = runTest {
        authenticate()
        server.enqueue(MockResponse().setResponseCode(201).setBody("""{"id":"c-9","direction":"sent","peer":"team:l-box","text":"wake","sent_at":"2027-01-01T08:00:00Z"}"""))
        assertEquals("c-9", (client.wakeLauncherSession("team:l-box", "koine-1") as ApiResult.Success).value.id)
        val post = server.takeRequest()
        assertEquals("POST /api/v1/admin/launchers/team%3Al-box/sessions/koine-1/wake HTTP/1.1", post.requestLine)
        assertEquals("csrf1", post.getHeader("x-koine-csrf"))
    }

    @Test
    fun whetherAnAgentAsksHereIsReadAndSet() = runTest {
        authenticate()
        server.enqueue(MockResponse().setBody("""{"managed":false,"conversations":{"c-1":true}}"""))
        val policy = (client.fetchApprovalPolicy("team:m-1") as ApiResult.Success).value
        assertEquals("/api/v1/admin/approval-management/team%3Am-1", server.takeRequest().path)
        assertEquals(mapOf("c-1" to true), policy.conversations)

        server.enqueue(MockResponse().setResponseCode(204))
        assertTrue(client.setApprovalManaged("team:m-1", true) is ApiResult.Success)
        val put = server.takeRequest()
        assertEquals("PUT", put.method)
        assertEquals("csrf1", put.getHeader("x-koine-csrf"))
        // Without a conversation: the whole agent.
        assertEquals("""{"managed":true}""", put.body.readUtf8())

        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"disabled agent team:m-1"}"""))
        assertTrue((client.setApprovalManaged("team:m-1", true) as ApiResult.Failure).error is ApiError.Conflict)
        server.takeRequest()

        server.enqueue(MockResponse().setBody("""{"unseen":[{"agent":"team:m-1","count":3,"first":"2027-01-01T08:00:00Z","last":"2027-01-01T09:00:00Z"}]}"""))
        assertEquals(3, (client.fetchUnseen() as ApiResult.Success).value.unseen.single().count)
        server.takeRequest()
        server.enqueue(MockResponse().setResponseCode(204))
        client.hideUnseen("team:m-1")
        assertEquals("POST /api/v1/admin/confirmations/unseen/team%3Am-1/hide HTTP/1.1", server.takeRequest().requestLine)
    }

    @Test
    fun theRecordIsReadClearedAndSent() = runTest {
        authenticate()
        server.enqueue(
            MockResponse().setBody(
                """{"keep":"full","days_kept":30,"total":1,"rows":[{"first":{"id":"r1","agent":"team:m-1","at":"2027-01-01T09:00:00Z",
                "client":"codex","tool":"Bash","command":"ls","group":"ls","forms":["piped"],"risky":false,"why":"no_rule","left":null,"outcome":"expired"},
                "times":[{"id":"r1","at":"2027-01-01T09:00:00Z","outcome":"expired","ended_at":null,"not_run":true,"left":null,
                "cwd":"","host":"","asked":null,"cut":false,"reason":null,"expires_at":null,"cleared":false}],
                "again_since_cleared":"2027-01-01T08:00:00Z"}],"more_rows":0,"more_requests":0,"mark":7,"now":"2027-01-01T10:00:00Z",
                "cleared":0,"last_clear":null}""",
            ),
        )
        val got = (client.fetchRequests(RecordFilter(RecordPeriod.Cleared, "team:m-1", " a&b ")) as ApiResult.Success).value
        assertEquals(
            "/api/v1/admin/confirmations?rows=true&seen=true&days=30&cleared=true&agent=team%3Am-1&q=a%26b",
            server.takeRequest().path,
        )
        assertEquals(listOf("piped"), got.rows.single().first.forms)

        server.enqueue(MockResponse().setBody("""{"id":"cc-1"}"""))
        assertEquals("cc-1", (client.clearRequests(ClearRequest(7, "2027-01-01T10:00:00Z")) as ApiResult.Success).value.id)
        assertEquals("""{"mark":7,"painted":"2027-01-01T10:00:00Z"}""", server.takeRequest().body.readUtf8())
        server.enqueue(MockResponse().setResponseCode(204))
        client.undoClearRequests("cc-1")
        assertEquals("DELETE /api/v1/admin/confirmations/clear/cc-1 HTTP/1.1", server.takeRequest().requestLine)
        server.enqueue(MockResponse().setResponseCode(204))
        client.removeRecordReader("team:m-1")
        assertEquals("DELETE /api/v1/admin/confirmations/readers/team%3Am-1 HTTP/1.1", server.takeRequest().requestLine)

        // A long log goes whole.
        server.enqueue(MockResponse().setResponseCode(204))
        val text = "x".repeat(4_000_000)
        assertTrue(client.fixRequests(FixRequest("team:m-1", "hola", file = LogFile("l.md", text))) is ApiResult.Success)
        assertTrue(server.takeRequest().bodySize > 4_000_000)
    }
}
