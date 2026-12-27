package dev.koine.android.data.push

import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import dev.koine.android.ui.AppViewModel
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread

/**
 * Verifies real OkHttp call cancellation via [KoineHttpClient] against a live loopback
 * TCP server that accepts connections and never sends a response (matching MockWebServer's
 * NO_RESPONSE socket policy). Without cancellable `enqueue` + `call.cancel()`, these tests
 * would block for OkHttp's 20-second readTimeout instead of completing within ~500 ms.
 */
class HttpTimeoutCancellationTest {

    private class FakeStorage(
        private var stored: StoredSession? = null,
    ) : SessionStorage {
        override fun loadSession(): StoredSession? = stored
        override fun saveSession(serverUrl: String, cookie: String, username: String) {
            stored = StoredSession(serverUrl, cookie, username)
        }
        override fun clearSessionKeepServerUrl() {
            stored = null
        }
        override fun loadLastServerUrl(): String = stored?.serverUrl.orEmpty()
        override fun saveLastServerUrl(serverUrl: String) = Unit
    }

    /**
     * Loopback TCP server: serves `/api/v1/auth/session` with 200 OK so [KoineHttpClient]
     * holds a real active session, and accepts-without-responding on every subsequent request.
     */
    private class HangingLoopbackServer : AutoCloseable {
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val baseUrl: String get() = "http://127.0.0.1:${server.localPort}"
        private val acceptedSockets = CopyOnWriteArrayList<Socket>()

        init {
            thread(isDaemon = true, name = "hanging-loopback-server") {
                while (!server.isClosed) {
                    val socket = runCatching { server.accept() }.getOrNull() ?: break
                    acceptedSockets += socket
                    thread(isDaemon = true) {
                        runCatching {
                            val reader = BufferedReader(InputStreamReader(socket.getInputStream()))
                            val requestLine = reader.readLine() ?: return@runCatching
                            while (true) {
                                val line = reader.readLine()
                                if (line.isNullOrEmpty()) break
                            }
                            if (requestLine.startsWith("GET /api/v1/auth/session ")) {
                                val body = """{"username":"admin","csrf":"csrf-1","expires_at":"2026-12-28T00:00:00Z"}"""
                                val resp = "HTTP/1.1 200 OK\r\n" +
                                    "Content-Type: application/json\r\n" +
                                    "Content-Length: ${body.length}\r\n" +
                                    "Connection: close\r\n\r\n" +
                                    body
                                socket.getOutputStream().write(resp.toByteArray())
                                socket.getOutputStream().flush()
                                socket.close()
                            } else {
                                // Intentionally hold socket open without responding until client cancels.
                                Thread.sleep(30_000L)
                            }
                        }
                    }
                }
            }
        }

        override fun close() {
            runCatching { server.close() }
            for (s in acceptedSockets) {
                runCatching { s.close() }
            }
        }
    }

    @Test
    fun pushNotificationProcessorCancelsRealHangingHttpWithinDeadline() = runBlocking {
        HangingLoopbackServer().use { srv ->
            val storage = FakeStorage(StoredSession(srv.baseUrl, "cookie-1", "admin"))
            val client = KoineHttpClient(storage = storage, allowDevLocalhostTls = false)
            val restored = client.restoreSession()
            assertTrue("Expected session restore to succeed, got $restored", restored is ApiResult.Success)

            val generics = mutableListOf<String>()
            val processor = PushNotificationProcessor(
                getCurrentSession = { client.currentSession() },
                restoreSession = { client.restoreSession() },
                fetchApprovals = { client.fetchApprovals() },
                fetchConversationsActivity = { client.fetchConversationsActivity() },
                onCancelApproval = {},
                onShowApproval = {},
                onShowMessageUnread = { _, _ -> },
                onShowGeneric = { ch, _, _ -> generics += ch },
                timeoutMs = 500L,
            )

            val t0 = System.nanoTime()
            processor.handleEvent(KoinePushEvent.Approval("ap-hang-1"))
            val elapsedMs = (System.nanoTime() - t0) / 1_000_000L

            assertEquals(listOf(KoineNotificationHelper.CHANNEL_APPROVALS), generics)
            assertTrue(
                "Expected PushNotificationProcessor to cancel within 2500 ms, took ${elapsedMs} ms",
                elapsedMs < 2_500L,
            )
        }
    }

    @Test
    fun approvalActionProcessorCancelsRealHangingHttpWithinDeadline() = runBlocking {
        HangingLoopbackServer().use { srv ->
            val storage = FakeStorage(StoredSession(srv.baseUrl, "cookie-1", "admin"))
            val client = KoineHttpClient(storage = storage, allowDevLocalhostTls = false)
            val restored = client.restoreSession()
            assertTrue("Expected session restore to succeed, got $restored", restored is ApiResult.Success)

            val events = mutableListOf<String>()
            val processor = ApprovalActionProcessor(
                getCurrentSession = { client.currentSession() },
                restoreSession = { client.restoreSession() },
                decideApproval = { id, approved -> client.decideApproval(id, approved, null) },
                onCancelNotification = { events += "cancel:$it" },
                onShowAlreadyResolved = { events += "resolved:$it" },
                onShowTimedOut = { events += "timeout:$it" },
                onShowFailed = { events += "failed:$it" },
                timeoutMs = 500L,
            )

            val t0 = System.nanoTime()
            val outcome = processor.execute("ap-hang-2", approved = true)
            val elapsedMs = (System.nanoTime() - t0) / 1_000_000L

            assertEquals(ApprovalActionOutcome.TimedOut, outcome)
            assertEquals(listOf("timeout:ap-hang-2"), events)
            assertTrue(
                "Expected ApprovalActionProcessor to cancel within 2500 ms, took ${elapsedMs} ms",
                elapsedMs < 2_500L,
            )
        }
    }

    @Test
    fun autoOpenBlocksInstallablesAndAllowsDocuments() {
        assertTrue(AppViewModel.isBlockedAutoOpenAttachment("koine.apk", "application/vnd.android.package-archive"))
        assertTrue(AppViewModel.isBlockedAutoOpenAttachment("bundle.apks", "application/octet-stream"))
        assertTrue(AppViewModel.isBlockedAutoOpenAttachment("install.sh", "text/plain"))
        assertTrue(AppViewModel.isBlockedAutoOpenAttachment("payload.bin", "application/vnd.android.package-archive"))
        assertFalse(AppViewModel.isBlockedAutoOpenAttachment("report.pdf", "application/pdf"))
        assertFalse(AppViewModel.isBlockedAutoOpenAttachment("screenshot.png", "image/png"))
        assertFalse(AppViewModel.isBlockedAutoOpenAttachment("notes.txt", "text/plain"))
    }
}
