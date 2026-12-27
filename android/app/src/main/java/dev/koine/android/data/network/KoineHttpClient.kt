package dev.koine.android.data.network

import dev.koine.android.BuildConfig
import dev.koine.android.data.auth.SessionProvider
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalDecisionRequest
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ErrorResponse
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.LoginRequest
import dev.koine.android.data.model.LoginResponse
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.model.SessionResponse
import dev.koine.android.data.model.TotpRequest
import dev.koine.android.data.storage.SessionStorage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.security.SecureRandom
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

interface KoineApi {
    suspend fun fetchApprovals(): ApiResult<List<ApprovalItem>>
    suspend fun decideApproval(id: String, approved: Boolean, reason: String? = null): ApiResult<Unit>
}

class KoineHttpClient(
    private val storage: SessionStorage,
    private val allowDevLocalhostTls: Boolean = BuildConfig.ALLOW_DEV_LOCALHOST_TLS,
    private val customClient: OkHttpClient? = null,
) : SessionProvider, KoineApi {

    private val sessionLock = Mutex()

    @Volatile
    private var activeSession: ActiveSession? = null

    private val standardClient: OkHttpClient by lazy {
        customClient ?: buildClient(isSse = false)
    }

    val sseClient: OkHttpClient by lazy {
        customClient?.newBuilder()?.readTimeout(0, TimeUnit.MILLISECONDS)?.build()
            ?: buildClient(isSse = true)
    }

    override fun currentSession(): ActiveSession? = activeSession

    override fun lastServerUrl(): String = storage.loadLastServerUrl()

    override suspend fun restoreSession(): ApiResult<ActiveSession?> {
        val stored = storage.loadSession() ?: return ApiResult.Success(null)
        return fetchSessionWithCookie(stored.serverUrl, stored.cookie)
    }

    override suspend fun login(
        serverUrl: String,
        username: String,
        password: String,
    ): ApiResult<LoginStepResult> {
        val normalized = normalizeServerUrl(serverUrl)
            ?: return ApiResult.Failure(ApiError.BadRequest("Invalid HTTPS URL"))
        storage.saveLastServerUrl(normalized)

        val body = KoineJson.encodeToString(LoginRequest(username = username.trim(), password = password))
            .toRequestBody(JSON_MEDIA_TYPE)
        val request = Request.Builder()
            .url("$normalized/api/v1/auth/login")
            .post(body)
            .build()

        return execute(request) { response, rawBody ->
            val parsed = KoineJson.decodeFromString<LoginResponse>(rawBody)
            when (parsed.step) {
                "code" -> LoginStepResult.RequireCode(parsed.ticket)
                "enroll" -> LoginStepResult.RequireEnrollInWeb
                else -> throw IllegalStateException("Unexpected login step: ${parsed.step}")
            }
        }
    }

    override suspend fun verifyTotp(
        serverUrl: String,
        ticket: String,
        code: String,
    ): ApiResult<ActiveSession> {
        val normalized = normalizeServerUrl(serverUrl)
            ?: return ApiResult.Failure(ApiError.BadRequest("Invalid HTTPS URL"))

        val body = KoineJson.encodeToString(TotpRequest(ticket = ticket, code = code.trim()))
            .toRequestBody(JSON_MEDIA_TYPE)
        val request = Request.Builder()
            .url("$normalized/api/v1/auth/totp")
            .post(body)
            .build()

        return execute(request) { response, rawBody ->
            val cookie = extractSessionCookie(response.headers("Set-Cookie"))
                ?: throw IllegalStateException("Missing koine_session cookie")
            val parsed = KoineJson.decodeFromString<SessionResponse>(rawBody)
            val session = ActiveSession(
                serverUrl = normalized,
                username = parsed.username,
                cookie = cookie,
                csrf = parsed.csrf,
                expiresAt = parsed.expiresAt,
            )
            activeSession = session
            storage.saveSession(normalized, cookie, parsed.username)
            session
        }
    }

    override suspend fun refreshSession(): ApiResult<ActiveSession> = sessionLock.withLock {
        val existing = activeSession ?: storage.loadSession()?.let {
            ActiveSession(
                serverUrl = it.serverUrl,
                username = it.username.orEmpty(),
                cookie = it.cookie,
                csrf = "",
                expiresAt = "",
            )
        } ?: return ApiResult.Failure(ApiError.Unauthorized("No active session"))

        return fetchSessionWithCookie(existing.serverUrl, existing.cookie)
    }

    override suspend fun logout(): ApiResult<Unit> {
        val session = activeSession
        if (session == null) {
            clearLocalSession()
            return ApiResult.Success(Unit)
        }
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/auth/logout")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .header(CSRF_HEADER, session.csrf)
            .post(EMPTY_JSON_BODY)
            .build()

        val result = executeNoContent(request)
        clearLocalSession()
        return result
    }

    override fun clearLocalSession() {
        activeSession = null
        storage.clearSessionKeepServerUrl()
    }

    override suspend fun fetchApprovals(): ApiResult<List<ApprovalItem>> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/approvals")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()

        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<List<ApprovalItem>>(rawBody)
        }
    }

    override suspend fun decideApproval(
        id: String,
        approved: Boolean,
        reason: String?,
    ): ApiResult<Unit> {
        val trimmedReason = reason?.trim()?.takeIf { it.isNotEmpty() }?.let { truncateUtf8(it, MAX_REASON_BYTES) }
        val payload = KoineJson.encodeToString(
            ApprovalDecisionRequest(approved = approved, reason = trimmedReason),
        )
        val encodedId = URLEncoder.encode(id, StandardCharsets.UTF_8.name())

        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/approvals/$encodedId")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    private suspend fun fetchSessionWithCookie(
        serverUrl: String,
        cookie: String,
    ): ApiResult<ActiveSession> {
        val request = Request.Builder()
            .url("$serverUrl/api/v1/auth/session")
            .header("Cookie", "$SESSION_COOKIE=$cookie")
            .get()
            .build()

        return when (val result = execute(request) { _, rawBody ->
            val parsed = KoineJson.decodeFromString<SessionResponse>(rawBody)
            ActiveSession(
                serverUrl = serverUrl,
                username = parsed.username,
                cookie = cookie,
                csrf = parsed.csrf,
                expiresAt = parsed.expiresAt,
            )
        }) {
            is ApiResult.Success -> {
                activeSession = result.value
                storage.saveSession(serverUrl, cookie, result.value.username)
                result
            }
            is ApiResult.Failure -> {
                if (result.error is ApiError.Unauthorized) {
                    clearLocalSession()
                }
                result
            }
        }
    }

    /**
     * Executes a CSRF-protected mutation. On 403 (CSRF mismatch), refreshes the CSRF token
     * via GET /api/v1/auth/session and retries once as required by the API contract.
     */
    private suspend fun executeMutationWithCsrfRetry(
        buildRequest: (ActiveSession) -> Request,
    ): ApiResult<Unit> {
        val current = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val firstAttempt = executeNoContent(buildRequest(current))
        if (firstAttempt is ApiResult.Failure && firstAttempt.error is ApiError.CsrfInvalid) {
            return when (val refreshed = refreshSession()) {
                is ApiResult.Success -> executeNoContent(buildRequest(refreshed.value))
                is ApiResult.Failure -> refreshed
            }
        }
        return firstAttempt
    }

    private suspend fun <T> execute(
        request: Request,
        parse: (Response, String) -> T,
    ): ApiResult<T> = withContext(Dispatchers.IO) {
        try {
            standardClient.newCall(request).execute().use { response ->
                val rawBody = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext ApiResult.Failure(mapError(response, rawBody))
                }
                ApiResult.Success(parse(response, rawBody))
            }
        } catch (e: IOException) {
            ApiResult.Failure(ApiError.Network(e.message ?: "Network error"))
        } catch (e: Exception) {
            ApiResult.Failure(ApiError.Http(0, e.message ?: "Unexpected error"))
        }
    }

    private suspend fun executeNoContent(request: Request): ApiResult<Unit> = withContext(Dispatchers.IO) {
        try {
            standardClient.newCall(request).execute().use { response ->
                val rawBody = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext ApiResult.Failure(mapError(response, rawBody))
                }
                ApiResult.Success(Unit)
            }
        } catch (e: IOException) {
            ApiResult.Failure(ApiError.Network(e.message ?: "Network error"))
        } catch (e: Exception) {
            ApiResult.Failure(ApiError.Http(0, e.message ?: "Unexpected error"))
        }
    }

    private fun mapError(response: Response, rawBody: String): ApiError {
        val message = runCatching {
            KoineJson.decodeFromString<ErrorResponse>(rawBody).error
        }.getOrDefault("").ifBlank { response.message.ifBlank { "HTTP ${response.code}" } }

        return when (response.code) {
            400 -> ApiError.BadRequest(message)
            401 -> ApiError.Unauthorized(message)
            403 -> ApiError.CsrfInvalid(message)
            409 -> ApiError.Conflict(message)
            413 -> ApiError.PayloadTooLarge(message)
            429, 503 -> {
                val retryAfter = response.header("Retry-After")?.toIntOrNull()?.coerceAtLeast(1) ?: 5
                ApiError.RateLimited(retryAfter, message)
            }
            502 -> ApiError.BrokerUnavailable(message)
            else -> ApiError.Http(response.code, message)
        }
    }

    private fun buildClient(isSse: Boolean): OkHttpClient {
        val builder = OkHttpClient.Builder()
            .connectTimeout(15, TimeUnit.SECONDS)
            .writeTimeout(15, TimeUnit.SECONDS)
            .readTimeout(if (isSse) 0 else 20, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)

        if (allowDevLocalhostTls) {
            configureDevLocalhostTls(builder)
        }

        return builder.build()
    }

    /**
     * Debug-only TLS relaxation strictly scoped to loopback/emulator hosts so
     * `make dev-up` + `adb reverse tcp:18443 tcp:18443` works without weakening
     * release builds or trusting arbitrary remote hosts.
     */
    private fun configureDevLocalhostTls(builder: OkHttpClient.Builder) {
        val systemTrustManager = defaultTrustManager()
        val devTrustManager = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                systemTrustManager.checkClientTrusted(chain, authType)
            }

            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                val leaf = chain?.firstOrNull()
                val isLocalhostCert = leaf != null && isDevLocalhostCertificate(leaf)
                if (!isLocalhostCert) {
                    systemTrustManager.checkServerTrusted(chain, authType)
                }
            }

            override fun getAcceptedIssuers(): Array<X509Certificate> = systemTrustManager.acceptedIssuers
        }

        val sslContext = SSLContext.getInstance("TLS")
        sslContext.init(null, arrayOf(devTrustManager), SecureRandom())
        builder.sslSocketFactory(sslContext.socketFactory, devTrustManager)
        builder.hostnameVerifier(
            HostnameVerifier { hostname, session ->
                if (hostname in DEV_LOCAL_HOSTS) {
                    true
                } else {
                    okhttp3.internal.tls.OkHostnameVerifier.verify(hostname, session)
                }
            },
        )
    }

    private fun isDevLocalhostCertificate(cert: X509Certificate): Boolean {
        val subject = cert.subjectX500Principal.name.lowercase()
        if (subject.contains("cn=localhost")) return true
        val sans = runCatching { cert.subjectAlternativeNames }.getOrNull() ?: return false
        return sans.any { entry ->
            val value = entry.getOrNull(1)?.toString()?.lowercase()
            value in DEV_LOCAL_HOSTS
        }
    }

    private fun defaultTrustManager(): X509TrustManager {
        val factory = javax.net.ssl.TrustManagerFactory.getInstance(
            javax.net.ssl.TrustManagerFactory.getDefaultAlgorithm(),
        )
        factory.init(null as java.security.KeyStore?)
        return factory.trustManagers.filterIsInstance<X509TrustManager>().first()
    }

    companion object {
        const val SESSION_COOKIE = "koine_session"
        const val CSRF_HEADER = "x-koine-csrf"
        const val MAX_REASON_BYTES = 1024

        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
        private val EMPTY_JSON_BODY = "".toRequestBody(null)
        private val DEV_LOCAL_HOSTS = setOf("localhost", "127.0.0.1", "10.0.2.2")

        fun normalizeServerUrl(input: String): String? {
            val trimmed = input.trim().trimEnd('/')
            if (trimmed.isBlank()) return null
            val parsed = trimmed.toHttpUrlOrNull() ?: return null
            if (!parsed.isHttps) return null
            return parsed.toString().trimEnd('/')
        }

        fun extractSessionCookie(setCookieHeaders: List<String>): String? {
            for (header in setCookieHeaders) {
                val pair = header.substringBefore(';').trim()
                val eq = pair.indexOf('=')
                if (eq > 0) {
                    val name = pair.substring(0, eq).trim()
                    val value = pair.substring(eq + 1).trim()
                    if (name == SESSION_COOKIE && value.isNotEmpty()) {
                        return value
                    }
                }
            }
            return null
        }

        fun truncateUtf8(input: String, maxBytes: Int): String {
            val bytes = input.toByteArray(StandardCharsets.UTF_8)
            if (bytes.size <= maxBytes) return input
            var end = maxBytes
            while (end > 0 && (bytes[end].toInt() and 0xC0) == 0x80) {
                end--
            }
            return String(bytes, 0, end, StandardCharsets.UTF_8)
        }
    }
}
