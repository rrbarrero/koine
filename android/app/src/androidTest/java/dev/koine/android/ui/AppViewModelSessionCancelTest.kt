package dev.koine.android.ui

import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Verifies with a real AppViewModel instance that logout cancels in-flight favorite
 * and message-send jobs and ignores late responses so nothing leaks into the logged-out state.
 */
class AppViewModelSessionCancelTest {

    @Test
    fun logoutCancelsInFlightFavoriteAndSendAndKeepsLoggedOutStateClean() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val favoriteStarted = CountDownLatch(1)
        val sendStarted = CountDownLatch(1)
        val releaseDelayed = CountDownLatch(1)

        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                val (code, body) = when {
                    path == "/api/v1/auth/session" -> 200 to
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-29T00:00:00Z"}"""
                    path == "/api/v1/auth/logout" -> 204 to ""
                    path == "/api/v1/admin/approvals" -> 200 to "[]"
                    path == "/api/v1/admin/groups" -> 200 to "[]"
                    path == "/api/v1/admin/agents" -> 200 to "[]"
                    path == "/api/v1/admin/conversations" -> 200 to
                        """{"agents":[],"groups":[],"favorites":[]}"""
                    path.startsWith("/api/v1/admin/conversations/") && req.method == "GET" -> 200 to
                        """{"attachments":false,"messages":[]}"""
                    path.startsWith("/api/v1/admin/conversations/") && req.method == "POST" -> {
                        sendStarted.countDown()
                        releaseDelayed.await(3, TimeUnit.SECONDS)
                        201 to """{"id":"m1","peer":"default:a1","direction":"sent","from":"operator","to":"default:a1","text":"hi","at":"2026-12-28T10:00:00Z"}"""
                    }
                    path.startsWith("/api/v1/admin/favorites/") -> {
                        favoriteStarted.countDown()
                        releaseDelayed.await(3, TimeUnit.SECONDS)
                        401 to """{"error":"expired"}"""
                    }
                    else -> 200 to "{}"
                }
                Response.Builder()
                    .request(req)
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message("OK")
                    .body(body.toResponseBody(jsonType))
                    .build()
            }
            .build()

        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "sess1", "admin")
            private var lastUrl = baseUrl
            override fun saveLastServerUrl(serverUrl: String) { lastUrl = serverUrl }
            override fun loadLastServerUrl(): String = lastUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
                lastUrl = serverUrl
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val httpClient = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = fakeOkHttp,
        )
        val vm = AppViewModel(
            application = app,
            httpClient = httpClient,
            sseClient = KoineSseClient(httpClient.sseClient),
            biometricStore = BiometricDeviceStore(app),
            autoRestoreSession = false,
        )

        vm.retryRestoreSession()
        repeat(40) {
            if (vm.uiState.value.screen == AppScreen.Main && vm.uiState.value.favoritesSupported) return@repeat
            delay(50)
        }
        assertEquals(AppScreen.Main, vm.uiState.value.screen)
        assertTrue(vm.uiState.value.favoritesSupported)

        // Start BOTH an in-flight favorite toggle AND an in-flight message send
        val target = ChatTarget.Agent("default:a1")
        vm.openChat(target)
        vm.onDraftChange(target, "Should not leak after logout")
        vm.toggleFavorite(target)
        vm.sendCurrentMessage()

        assertTrue("Favorite HTTP call did not start", favoriteStarted.await(2, TimeUnit.SECONDS))
        assertTrue("Send HTTP call did not start", sendStarted.await(2, TimeUnit.SECONDS))

        // Log out while both HTTP calls are blocked in flight, then release their responses
        vm.logout()
        delay(100)
        releaseDelayed.countDown()
        delay(400)

        val finalState = vm.uiState.value
        assertEquals(AppScreen.Login, finalState.screen)
        assertFalse("Late 401 favorite must not trigger sessionExpiredNotice", finalState.loginState.sessionExpiredNotice)
        assertTrue("Favorites must stay empty after logout", finalState.favorites.isEmpty())
        assertTrue("Agent summaries must stay empty after logout", finalState.agentSummaries.isEmpty())
        assertTrue("Failed messages must stay empty after logout", finalState.failedMessages.isEmpty())
        assertTrue("Voluntary logout must NOT restore in-flight send to drafts", finalState.drafts.isEmpty())
    }

    @Test
    fun sessionExpiryCancelsInFlightSendAndPreservesTextAsDraft() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val sendStarted = CountDownLatch(1)
        val releaseSend = CountDownLatch(1)

        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                val (code, body) = when {
                    path == "/api/v1/auth/session" -> 200 to
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-29T00:00:00Z"}"""
                    path == "/api/v1/admin/approvals" -> 200 to "[]"
                    path == "/api/v1/admin/groups" -> 200 to "[]"
                    path == "/api/v1/admin/agents" -> 200 to "[]"
                    path == "/api/v1/admin/conversations" -> 200 to
                        """{"agents":[],"groups":[],"favorites":[]}"""
                    path.startsWith("/api/v1/admin/conversations/") && req.method == "GET" -> 200 to
                        """{"attachments":false,"messages":[]}"""
                    path.startsWith("/api/v1/admin/conversations/") && req.method == "POST" -> {
                        sendStarted.countDown()
                        releaseSend.await(3, TimeUnit.SECONDS)
                        201 to """{"id":"m1","peer":"default:a1","direction":"sent","from":"operator","to":"default:a1","text":"Unsent draft text","at":"2026-12-28T10:00:00Z"}"""
                    }
                    // Another request triggers 401 session expiry while send is in flight!
                    path.startsWith("/api/v1/admin/favorites/") -> 401 to """{"error":"expired"}"""
                    else -> 200 to "{}"
                }
                Response.Builder()
                    .request(req)
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message("OK")
                    .body(body.toResponseBody(jsonType))
                    .build()
            }
            .build()

        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "sess1", "admin")
            private var lastUrl = baseUrl
            override fun saveLastServerUrl(serverUrl: String) { lastUrl = serverUrl }
            override fun loadLastServerUrl(): String = lastUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
                lastUrl = serverUrl
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val httpClient = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = fakeOkHttp,
        )
        val vm = AppViewModel(
            application = app,
            httpClient = httpClient,
            sseClient = KoineSseClient(httpClient.sseClient),
            biometricStore = BiometricDeviceStore(app),
            autoRestoreSession = false,
        )

        vm.retryRestoreSession()
        repeat(40) {
            if (vm.uiState.value.screen == AppScreen.Main && vm.uiState.value.favoritesSupported) return@repeat
            delay(50)
        }
        assertEquals(AppScreen.Main, vm.uiState.value.screen)

        val target = ChatTarget.Agent("default:a1")
        vm.openChat(target)
        vm.onDraftChange(target, "Unsent draft text")
        vm.sendCurrentMessage()
        assertTrue("Send HTTP call did not start", sendStarted.await(2, TimeUnit.SECONDS))

        // Another request (toggleFavorite) gets 401 -> triggers handleSessionExpired while send is in flight
        vm.toggleFavorite(target)
        repeat(40) {
            if (vm.uiState.value.screen == AppScreen.Login) return@repeat
            delay(50)
        }
        releaseSend.countDown()
        delay(200)

        val finalState = vm.uiState.value
        assertEquals(AppScreen.Login, finalState.screen)
        assertTrue("Expected sessionExpiredNotice", finalState.loginState.sessionExpiredNotice)
        assertEquals(
            "In-flight send text must be recovered into drafts on session expiry",
            "Unsent draft text",
            finalState.drafts[target.key],
        )
    }

    @Test
    fun sendOwn401PreservesSingleDraftAndMergesNewDraftForAgent() = runBlocking {
        assertOwn401DraftBehavior(
            target = ChatTarget.Agent("default:a1"),
            withNewDraft = null,
            expectedDraft = "hola",
        )
        assertOwn401DraftBehavior(
            target = ChatTarget.Agent("default:a1"),
            withNewDraft = "nuevo borrador",
            expectedDraft = "hola\nnuevo borrador",
        )
    }

    @Test
    fun sendOwn401PreservesSingleDraftAndMergesNewDraftForGroup() = runBlocking {
        assertOwn401DraftBehavior(
            target = ChatTarget.Group("default:ops", "default", "ops"),
            withNewDraft = null,
            expectedDraft = "hola grupo",
        )
        assertOwn401DraftBehavior(
            target = ChatTarget.Group("default:ops", "default", "ops"),
            withNewDraft = "segundo mensaje",
            expectedDraft = "hola grupo\nsegundo mensaje",
        )
    }

    private suspend fun assertOwn401DraftBehavior(
        target: ChatTarget,
        withNewDraft: String?,
        expectedDraft: String,
    ) {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as KoineApplication
        val baseUrl = "https://localhost:18443"
        val sendStarted = CountDownLatch(1)
        val releaseSend = CountDownLatch(1)
        val initialText = if (target is ChatTarget.Group) "hola grupo" else "hola"

        val jsonType = "application/json; charset=utf-8".toMediaType()
        val fakeOkHttp = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val req = chain.request()
                val path = req.url.encodedPath
                val (code, body) = when {
                    path == "/api/v1/auth/session" -> 200 to
                        """{"username":"admin","csrf":"csrf1","expires_at":"2026-12-29T00:00:00Z"}"""
                    path == "/api/v1/admin/approvals" -> 200 to "[]"
                    path == "/api/v1/admin/groups" -> 200 to
                        """[{"id":"default:ops","namespace":"default","name":"ops","members":["a1"]}]"""
                    path == "/api/v1/admin/agents" -> 200 to "[]"
                    path == "/api/v1/admin/conversations" -> 200 to
                        """{"agents":[],"groups":[],"favorites":[]}"""
                    req.method == "GET" && (path.startsWith("/api/v1/admin/conversations/") || path.endsWith("/conversation")) -> 200 to
                        """{"attachments":false,"messages":[]}"""
                    req.method == "POST" && (path.startsWith("/api/v1/admin/conversations/") || path.endsWith("/messages")) -> {
                        sendStarted.countDown()
                        releaseSend.await(3, TimeUnit.SECONDS)
                        401 to """{"error":"expired"}"""
                    }
                    else -> 200 to "{}"
                }
                Response.Builder()
                    .request(req)
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message("OK")
                    .body(body.toResponseBody(jsonType))
                    .build()
            }
            .build()

        val storage = object : SessionStorage {
            private var stored: StoredSession? = StoredSession(baseUrl, "sess1", "admin")
            private var lastUrl = baseUrl
            override fun saveLastServerUrl(serverUrl: String) { lastUrl = serverUrl }
            override fun loadLastServerUrl(): String = lastUrl
            override fun saveSession(serverUrl: String, cookie: String, username: String) {
                stored = StoredSession(serverUrl, cookie, username)
                lastUrl = serverUrl
            }
            override fun loadSession(): StoredSession? = stored
            override fun clearSessionKeepServerUrl() { stored = null }
        }
        val httpClient = KoineHttpClient(
            storage = storage,
            allowDevLocalhostTls = false,
            customClient = fakeOkHttp,
        )
        val vm = AppViewModel(
            application = app,
            httpClient = httpClient,
            sseClient = KoineSseClient(httpClient.sseClient),
            biometricStore = BiometricDeviceStore(app),
            autoRestoreSession = false,
        )

        vm.retryRestoreSession()
        repeat(40) {
            if (vm.uiState.value.screen == AppScreen.Main) return@repeat
            delay(50)
        }
        assertEquals(AppScreen.Main, vm.uiState.value.screen)

        vm.openChat(target)
        vm.onDraftChange(target, initialText)
        vm.sendCurrentMessage()
        assertTrue("Send HTTP call did not start", sendStarted.await(2, TimeUnit.SECONDS))

        if (withNewDraft != null) {
            vm.onDraftChange(target, withNewDraft)
        }
        releaseSend.countDown()

        repeat(40) {
            if (vm.uiState.value.screen == AppScreen.Login) return@repeat
            delay(50)
        }
        assertEquals(AppScreen.Login, vm.uiState.value.screen)
        assertTrue(vm.uiState.value.loginState.sessionExpiredNotice)
        assertEquals(expectedDraft, vm.uiState.value.drafts[target.key])
    }
}
