package dev.koine.android.data.network

import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.test.runTest
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private class InMemorySessionStorage : SessionStorage {
    var stored: StoredSession? = null
    var lastUrl: String = ""

    override fun loadSession(): StoredSession? = stored
    override fun saveSession(serverUrl: String, cookie: String, username: String) {
        stored = StoredSession(serverUrl, cookie, username)
        lastUrl = serverUrl
    }
    override fun clearSessionKeepServerUrl() {
        stored = null
    }
    override fun loadLastServerUrl(): String = lastUrl
    override fun saveLastServerUrl(serverUrl: String) {
        lastUrl = serverUrl
    }
}

class KoineHttpClientTest {

    @Test
    fun normalizeServerUrlRequiresHttps() {
        assertEquals("https://bus.example.com", KoineHttpClient.normalizeServerUrl("https://bus.example.com/"))
        assertEquals("https://localhost:18443", KoineHttpClient.normalizeServerUrl("  https://localhost:18443/ "))
        assertNull(KoineHttpClient.normalizeServerUrl("http://bus.example.com"))
        assertNull(KoineHttpClient.normalizeServerUrl("not a url"))
    }

    @Test
    fun truncateUtf8RespectsByteLimitWithoutSplittingCodePoints() {
        val text = "á".repeat(600) // 1200 UTF-8 bytes
        val truncated = KoineHttpClient.truncateUtf8(text, 1024)
        assertTrue(truncated.toByteArray(Charsets.UTF_8).size <= 1024)
        assertEquals(512, truncated.length)
    }

    @Test
    fun loginTotpAndCsrfRetryOn403() = runTest {
        val storage = InMemorySessionStorage()
        var decideAttempts = 0
        val seenCsrf = mutableListOf<String?>()

        val fakeClient = OkHttpClient.Builder()
            .addInterceptor(
                Interceptor { chain ->
                    val req = chain.request()
                    val path = req.url.encodedPath
                    when {
                        path == "/api/v1/auth/login" -> jsonResponse(
                            req,
                            200,
                            """{"step":"code","ticket":"tkt-1"}""",
                        )
                        path == "/api/v1/auth/totp" -> jsonResponse(
                            req,
                            200,
                            """{"username":"admin","csrf":"csrf-old","expires_at":"2026-12-28T00:00:00Z"}""",
                            setCookie = "koine_session=cookie-abc; HttpOnly; Secure; SameSite=Strict",
                        )
                        path == "/api/v1/auth/session" -> jsonResponse(
                            req,
                            200,
                            """{"username":"admin","csrf":"csrf-fresh","expires_at":"2026-12-28T00:00:00Z"}""",
                        )
                        path == "/api/v1/admin/approvals/apr-1" -> {
                            decideAttempts++
                            val csrf = req.header(KoineHttpClient.CSRF_HEADER)
                            seenCsrf += csrf
                            if (csrf == "csrf-old") {
                                jsonResponse(req, 403, """{"error":"invalid csrf"}""")
                            } else {
                                jsonResponse(req, 204, "")
                            }
                        }
                        else -> jsonResponse(req, 404, """{"error":"not found"}""")
                    }
                },
            )
            .build()

        val client = KoineHttpClient(storage = storage, allowDevLocalhostTls = false, customClient = fakeClient)

        val login = client.login("https://bus.example.com", "admin", "secret")
        assertTrue(login is ApiResult.Success)
        assertEquals(LoginStepResult.RequireCode("tkt-1"), (login as ApiResult.Success).value)

        val totp = client.verifyTotp("https://bus.example.com", "tkt-1", "123456")
        assertTrue(totp is ApiResult.Success)
        assertEquals("cookie-abc", storage.loadSession()?.cookie)

        val decide = client.decideApproval("apr-1", approved = true, reason = null)
        assertTrue(decide is ApiResult.Success)
        assertEquals(2, decideAttempts)
        assertEquals(listOf("csrf-old", "csrf-fresh"), seenCsrf)
        assertEquals("csrf-fresh", client.currentSession()?.csrf)
    }

    @Test
    fun enrollStepReturnsRequireEnrollInWeb() = runTest {
        val storage = InMemorySessionStorage()
        val fakeClient = OkHttpClient.Builder()
            .addInterceptor { chain ->
                jsonResponse(
                    chain.request(),
                    200,
                    """{"step":"enroll","ticket":"t1","secret":"ABC","uri":"otpauth://..."}""",
                )
            }
            .build()

        val client = KoineHttpClient(storage = storage, allowDevLocalhostTls = false, customClient = fakeClient)
        val res = client.login("https://bus.example.com", "admin", "secret")
        assertEquals(ApiResult.Success(LoginStepResult.RequireEnrollInWeb), res)
    }

    @Test
    fun rateLimitParsesRetryAfterHeader() = runTest {
        val storage = InMemorySessionStorage()
        val fakeClient = OkHttpClient.Builder()
            .addInterceptor { chain ->
                Response.Builder()
                    .request(chain.request())
                    .protocol(Protocol.HTTP_1_1)
                    .code(429)
                    .message("Too Many Requests")
                    .addHeader("Retry-After", "42")
                    .body("""{"error":"slow down"}""".toResponseBody("application/json".toMediaType()))
                    .build()
            }
            .build()

        val client = KoineHttpClient(storage = storage, allowDevLocalhostTls = false, customClient = fakeClient)
        val res = client.login("https://bus.example.com", "admin", "secret")
        assertTrue(res is ApiResult.Failure)
        val err = (res as ApiResult.Failure).error
        assertTrue(err is ApiError.RateLimited)
        assertEquals(42, (err as ApiError.RateLimited).retryAfterSeconds)
    }

    private fun jsonResponse(
        request: okhttp3.Request,
        code: Int,
        body: String,
        setCookie: String? = null,
    ): Response {
        val builder = Response.Builder()
            .request(request)
            .protocol(Protocol.HTTP_1_1)
            .code(code)
            .message(if (code in 200..299) "OK" else "Error")
            .body(body.toResponseBody("application/json".toMediaType()))
        if (setCookie != null) {
            builder.addHeader("Set-Cookie", setCookie)
        }
        return builder.build()
    }
}
