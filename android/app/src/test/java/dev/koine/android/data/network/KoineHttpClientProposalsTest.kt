package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import java.io.IOException
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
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
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KoineHttpClientProposalsTest {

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

    private suspend fun authenticate(csrf: String = "csrf-tok") {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"$csrf","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        val res = client.restoreSession()
        assertTrue(res is ApiResult.Success)
        server.takeRequest()
    }

    @Test
    fun fetchProposalsParsesOpenDecidedAndRolesIncludingAllKinds() = runTest {
        authenticate()
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody(
                    """
                    {
                      "open": [
                        {
                          "id": "pr-00000001",
                          "agent": "team:m-ann",
                          "state": "open",
                          "reason": "the user said so",
                          "items": [
                            {"kind":"set_role","agent":"m-bob","role":"Deploys","before":{"role":""},"now":{"role":""},"others":true,"out_of_date":false},
                            {"kind":"describe_group","group":"ops","description":"New","before":{"description":"Old"},"now":{"description":"Old"},"others":false,"out_of_date":false},
                            {"kind":"create_group","group":"web","description":"Site","members":["m-ann"],"before":{},"now":{},"others":false,"out_of_date":false},
                            {"kind":"rename_group","group":"web","shown_name":"La web","before":{"shown_name":""},"now":{"shown_name":""},"others":false,"out_of_date":false},
                            {"kind":"add_members","group":"ops","members":["m-cid"],"before":{"members":[]},"now":{"members":[]},"others":false,"out_of_date":false},
                            {"kind":"remove_members","group":"ops","members":["m-bob"],"before":{"members":["m-bob"]},"now":{"members":["m-bob"]},"others":false,"out_of_date":false},
                            {"kind":"delete_group","group":"ops","before":{},"now":{"description":"Deploys","members":["m-ann","m-bob"],"coordinator":"m-ann","substitute":null,"open_tasks":[{"id":"t1","title":"Ship"}]},"others":false,"out_of_date":false}
                          ],
                          "created_at": "2026-12-30T10:00:00Z",
                          "expires_at": "2027-01-06T10:00:00Z",
                          "out_of_date": false,
                          "version": "v1"
                        },
                        {
                          "id": "pr-00000002",
                          "agent": "team:m-ann",
                          "state": "open",
                          "reason": "future",
                          "items": [
                            {"kind":"promote_agent","agent":"m-ann","before":{},"now":{},"others":false,"out_of_date":false}
                          ],
                          "created_at": "2026-12-30T10:01:00Z",
                          "expires_at": "2027-01-06T10:01:00Z",
                          "out_of_date": false,
                          "version": "v2"
                        }
                      ],
                      "decided": [
                        {
                          "id": "pr-00000000",
                          "agent": "team:m-bob",
                          "state": "rejected",
                          "reason": "try it",
                          "items": [
                            {"kind":"set_role","agent":"m-bob","role":"Tests","before":{"role":""}}
                          ],
                          "edited": null,
                          "note": "not now",
                          "created_at": "2026-12-29T10:00:00Z",
                          "decided_at": "2026-12-29T11:00:00Z",
                          "decided_by": "admin"
                        }
                      ],
                      "roles": [
                        {"agent":"team:m-bob","role":"Deploys","updated_at":"2026-12-29T11:00:00Z","updated_by":"admin"}
                      ]
                    }
                    """.trimIndent(),
                ),
        )

        val res = client.fetchProposals()
        assertTrue(res is ApiResult.Success)
        val overview = (res as ApiResult.Success).value
        val req = server.takeRequest()
        assertEquals("GET", req.method)
        assertEquals("/api/v1/admin/proposals", req.path)
        assertEquals("koine_session=cookie123", req.getHeader("Cookie"))

        assertEquals(2, overview.open.size)
        val proposal = overview.open[0]
        assertEquals("pr-00000001", proposal.id)
        assertEquals("v1", proposal.version)
        assertFalse(proposal.outOfDate)
        assertEquals(
            listOf(
                "set_role",
                "describe_group",
                "create_group",
                "rename_group",
                "add_members",
                "remove_members",
                "delete_group",
            ),
            proposal.items.map { it.kind },
        )
        assertEquals(true, proposal.items[0].others)
        assertEquals("Old", proposal.items[1].before.description)
        assertEquals("Ship", proposal.items[6].now.openTasks?.single()?.title)
        assertEquals("promote_agent", overview.open[1].items.single().kind)
        assertEquals("rejected", overview.decided.single().state)
        assertEquals("not now", overview.decided.single().note)
        assertEquals("Deploys", overview.roles.single().role)
    }

    @Test
    fun approveWithAndWithoutChangesSendsOnlyExpectedJsonAndCsrf() = runTest {
        authenticate()

        server.enqueue(MockResponse().setResponseCode(204))
        val plain = client.approveProposal("pr-00000001", "v1")
        assertTrue(plain is ApiResult.Success)
        val plainReq = server.takeRequest()
        assertEquals("POST", plainReq.method)
        assertEquals("/api/v1/admin/proposals/pr-00000001/approve", plainReq.path)
        assertEquals("csrf-tok", plainReq.getHeader("X-Koine-Csrf"))
        val plainBody = KoineJson.parseToJsonElement(plainReq.body.readUtf8()).jsonObject
        assertEquals(setOf("version"), plainBody.keys)
        assertEquals("v1", plainBody["version"]?.jsonPrimitive?.content)

        server.enqueue(MockResponse().setResponseCode(204))
        val edited = client.approveProposal(
            "pr-00000001",
            "v2",
            changes = listOf(
                ProposalChange(kind = "set_role", agent = "m-bob", role = "Leads"),
                ProposalChange(kind = "describe_group", group = "ops", description = "Both"),
                ProposalChange(kind = "delete_group", group = "ops"),
            ),
        )
        assertTrue(edited is ApiResult.Success)
        val editReq = server.takeRequest()
        assertEquals("/api/v1/admin/proposals/pr-00000001/approve", editReq.path)
        val editBody = KoineJson.parseToJsonElement(editReq.body.readUtf8()).jsonObject
        assertEquals(setOf("version", "changes"), editBody.keys)
        val changes = editBody["changes"]!!.jsonArray
        assertEquals(3, changes.size)
        val role = changes[0].jsonObject
        assertEquals(setOf("kind", "agent", "role"), role.keys)
        assertEquals("set_role", role["kind"]?.jsonPrimitive?.content)
        assertEquals("m-bob", role["agent"]?.jsonPrimitive?.content)
        assertEquals("Leads", role["role"]?.jsonPrimitive?.content)
        val description = changes[1].jsonObject
        assertEquals(setOf("kind", "group", "description"), description.keys)
        assertEquals("Both", description["description"]?.jsonPrimitive?.content)
        val deleteGroup = changes[2].jsonObject
        assertEquals(setOf("kind", "group"), deleteGroup.keys)
        assertFalse("before" in deleteGroup.keys)
        assertFalse("now" in deleteGroup.keys)
    }

    @Test
    fun rejectSendsReasonEvenWhenEmpty() = runTest {
        authenticate()

        server.enqueue(MockResponse().setResponseCode(204))
        val res = client.rejectProposal("pr-00000001", "Bob is on holiday")
        assertTrue(res is ApiResult.Success)
        val req = server.takeRequest()
        assertEquals("POST", req.method)
        assertEquals("/api/v1/admin/proposals/pr-00000001/reject", req.path)
        assertEquals("csrf-tok", req.getHeader("X-Koine-Csrf"))
        val body = KoineJson.parseToJsonElement(req.body.readUtf8()).jsonObject
        assertEquals(setOf("reason"), body.keys)
        assertEquals("Bob is on holiday", body["reason"]?.jsonPrimitive?.content)

        server.enqueue(MockResponse().setResponseCode(204))
        val empty = client.rejectProposal("pr-00000002")
        assertTrue(empty is ApiResult.Success)
        val emptyReq = server.takeRequest()
        val emptyBody = KoineJson.parseToJsonElement(emptyReq.body.readUtf8()).jsonObject
        assertEquals("", emptyBody["reason"]?.jsonPrimitive?.content)
    }

    @Test
    fun mapsBadRequestNotFoundAndConflict() = runTest {
        authenticate()

        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"no proposals route"}"""))
        val notFound = client.fetchProposals()
        assertTrue(notFound is ApiResult.Failure && notFound.error is ApiError.NotFound)

        server.enqueue(MockResponse().setResponseCode(400).setBody("""{"error":"role has 1001 characters"}"""))
        val bad = client.approveProposal("pr-00000001", "v1")
        assertTrue(bad is ApiResult.Failure && bad.error is ApiError.BadRequest)
        val badError = (bad as ApiResult.Failure).error as ApiError.BadRequest
        assertTrue(badError.message.contains("1001"))

        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"what it changes was edited meanwhile"}"""))
        val stale = client.approveProposal("pr-00000001", "v-old")
        assertTrue(stale is ApiResult.Failure && stale.error is ApiError.Conflict)

        server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"already decided"}"""))
        val decided = client.rejectProposal("pr-00000001", "")
        assertTrue(decided is ApiResult.Failure && decided.error is ApiError.Conflict)
    }

    @Test
    fun csrf403RefreshesSessionAndRetriesApproveAndRejectOnce() = runTest {
        authenticate(csrf = "csrf-old")

        server.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"invalid csrf"}"""))
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-fresh","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        server.enqueue(MockResponse().setResponseCode(204))
        val approve = client.approveProposal("pr-00000001", "v1")
        assertTrue(approve is ApiResult.Success)

        val firstApprove = server.takeRequest()
        assertEquals("/api/v1/admin/proposals/pr-00000001/approve", firstApprove.path)
        assertEquals("csrf-old", firstApprove.getHeader("X-Koine-Csrf"))
        val refresh = server.takeRequest()
        assertEquals("/api/v1/auth/session", refresh.path)
        val retriedApprove = server.takeRequest()
        assertEquals("/api/v1/admin/proposals/pr-00000001/approve", retriedApprove.path)
        assertEquals("csrf-fresh", retriedApprove.getHeader("X-Koine-Csrf"))
        assertEquals(firstApprove.body.readUtf8(), retriedApprove.body.readUtf8())
        assertEquals("csrf-fresh", client.currentSession()?.csrf)

        server.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"invalid csrf"}"""))
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-newer","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        server.enqueue(MockResponse().setResponseCode(204))
        val reject = client.rejectProposal("pr-00000001", "no")
        assertTrue(reject is ApiResult.Success)

        val firstReject = server.takeRequest()
        assertEquals("/api/v1/admin/proposals/pr-00000001/reject", firstReject.path)
        assertEquals("csrf-fresh", firstReject.getHeader("X-Koine-Csrf"))
        assertEquals("/api/v1/auth/session", server.takeRequest().path)
        val retriedReject = server.takeRequest()
        assertEquals("/api/v1/admin/proposals/pr-00000001/reject", retriedReject.path)
        assertEquals("csrf-newer", retriedReject.getHeader("X-Koine-Csrf"))
        assertEquals("csrf-newer", client.currentSession()?.csrf)
    }

    @Test
    fun networkFailureIsNotRetriedForApproveOrReject() = runTest {
        var approveAttempts = 0
        var rejectAttempts = 0
        val fakeClient = OkHttpClient.Builder()
            .addInterceptor(
                Interceptor { chain ->
                    val req = chain.request()
                    when {
                        req.url.encodedPath == "/api/v1/auth/session" -> jsonResponse(
                            req,
                            200,
                            """{"username":"admin","csrf":"csrf-tok","expires_at":"2026-12-31T00:00:00Z"}""",
                        )
                        req.url.encodedPath.endsWith("/approve") -> {
                            approveAttempts++
                            throw IOException("connection reset")
                        }
                        req.url.encodedPath.endsWith("/reject") -> {
                            rejectAttempts++
                            throw IOException("connection reset")
                        }
                        else -> jsonResponse(req, 404, """{"error":"not found"}""")
                    }
                },
            )
            .build()

        val storage = FakeStorage(
            StoredSession("https://bus.example.com", "cookie123", "admin"),
        )
        val custom = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = fakeClient,
        )
        assertTrue(custom.restoreSession() is ApiResult.Success)

        val approve = custom.approveProposal("pr-00000001", "v1")
        assertTrue(approve is ApiResult.Failure && approve.error is ApiError.Network)
        assertEquals(1, approveAttempts)

        val reject = custom.rejectProposal("pr-00000001", "no")
        assertTrue(reject is ApiResult.Failure && reject.error is ApiError.Network)
        assertEquals(1, rejectAttempts)
    }

    @Test
    fun parsesProposalsSseEventAsReloadSignal() {
        assertTrue(SseEventParser.parse("proposals", "changed") is SseEvent.ProposalsChanged)
    }

    @Test
    fun setAgentRoleSendsPutWithRoleAndNotifyAndRetriesOnlyOnCsrf() = runTest {
        authenticate("csrf-1")
        // First attempt 403 CSRF -> refresh session -> retry 204
        server.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"bad csrf"}"""))
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setBody("""{"username":"admin","csrf":"csrf-2","expires_at":"2026-12-31T00:00:00Z"}"""),
        )
        server.enqueue(MockResponse().setResponseCode(204))

        val res = client.setAgentRole("team:m-bob", "Handles releases", notify = true)
        assertTrue(res is ApiResult.Success)

        val first = server.takeRequest()
        assertEquals("PUT", first.method)
        assertEquals("/api/v1/admin/agents/team%3Am-bob/role", first.path)
        assertEquals("csrf-1", first.getHeader("x-koine-csrf"))
        val body = KoineJson.parseToJsonElement(first.body.readUtf8()).jsonObject
        assertEquals("Handles releases", body["role"]?.jsonPrimitive?.content)
        assertEquals("true", body["notify"]?.jsonPrimitive?.content)

        val refresh = server.takeRequest()
        assertEquals("/api/v1/auth/session", refresh.path)

        val retry = server.takeRequest()
        assertEquals("PUT", retry.method)
        assertEquals("csrf-2", retry.getHeader("x-koine-csrf"))

        // Clearing role with empty string and notify = false
        server.enqueue(MockResponse().setResponseCode(204))
        val clear = client.setAgentRole("team:m-bob", "", notify = false)
        assertTrue(clear is ApiResult.Success)
        val clearReq = server.takeRequest()
        val clearBody = KoineJson.parseToJsonElement(clearReq.body.readUtf8()).jsonObject
        assertEquals("", clearBody["role"]?.jsonPrimitive?.content)
        assertEquals("false", clearBody["notify"]?.jsonPrimitive?.content)
    }

    @Test
    fun setAgentRoleReturnsBadRequestOn400() = runTest {
        authenticate()
        server.enqueue(MockResponse().setResponseCode(400).setBody("""{"error":"role too long"}"""))
        val res = client.setAgentRole("team:m-bob", "x", notify = false)
        assertTrue(res is ApiResult.Failure && res.error is ApiError.BadRequest)
    }

    private fun jsonResponse(
        request: okhttp3.Request,
        code: Int,
        body: String,
    ): Response = Response.Builder()
        .request(request)
        .protocol(Protocol.HTTP_1_1)
        .code(code)
        .message(if (code in 200..299) "OK" else "Error")
        .body(body.toResponseBody("application/json".toMediaType()))
        .build()
}
