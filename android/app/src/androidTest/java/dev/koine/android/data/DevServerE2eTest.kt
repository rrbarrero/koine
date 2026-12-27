package dev.koine.android.data

import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.storage.SecureSessionStore
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.nio.ByteBuffer
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.math.pow

/**
 * Live E2E verification against `make dev-up` + `adb reverse tcp:18443 tcp:18443`.
 * Opt-in via instrumentation arg `-e devE2e true` so offline test runs stay green.
 */
class DevServerE2eTest {

    @Test
    fun fullAuthKeystoreSseAndLogoutAgainstDevKoined() = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e devE2e true to run live dev server E2E", args.getString("devE2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()

        val client = KoineHttpClient(storage = store, allowDevLocalhostTls = true)
        val sseClient = KoineSseClient(client.sseClient)

        // 1. Login with dev credentials from deploy/docker-compose.dev.yml
        val loginRes = client.login(DEV_URL, DEV_USER, DEV_PASSWORD)
        assertTrue("Expected login success, got $loginRes", loginRes is ApiResult.Success)
        val step = (loginRes as ApiResult.Success).value
        assertTrue("Expected RequireCode step, got $step", step is LoginStepResult.RequireCode)
        val ticket = (step as LoginStepResult.RequireCode).ticket

        // 2. Verify live RFC 6238 TOTP code
        val code = generateTotp(DEV_TOTP_SECRET)
        val totpRes = client.verifyTotp(DEV_URL, ticket, code)
        assertTrue("Expected TOTP success, got $totpRes", totpRes is ApiResult.Success)
        val session = (totpRes as ApiResult.Success).value
        assertEquals(DEV_USER, session.username)
        assertTrue(session.csrf.isNotBlank())

        // 3. Verify Android Keystore persisted cookie restores cleanly via GET /api/v1/auth/session
        val freshClient = KoineHttpClient(storage = store, allowDevLocalhostTls = true)
        val restored = freshClient.restoreSession()
        assertTrue("Expected restoreSession success, got $restored", restored is ApiResult.Success)
        assertNotNull((restored as ApiResult.Success).value)
        assertEquals(DEV_USER, restored.value?.username)

        // 4. Verify GET /api/v1/admin/approvals
        val approvals = freshClient.fetchApprovals()
        assertTrue("Expected fetchApprovals success, got $approvals", approvals is ApiResult.Success)

        // 4b. Verify POST /api/v1/admin/approvals/{id} with real CSRF header hits koined (409 for unknown id)
        val decideRes = freshClient.decideApproval(
            id = "00000000-0000-0000-0000-000000000000",
            approved = false,
            reason = "e2e check",
        )
        assertTrue(
            "Expected Conflict from real koined for unknown approval id, got $decideRes",
            decideRes is ApiResult.Failure && decideRes.error is dev.koine.android.data.model.ApiError.Conflict,
        )

        // 5. Verify live SSE /api/v1/admin/events receives initial snapshot + approvals + host_labels
        val events = withTimeout(15_000L) {
            sseClient.streamEvents(
                sessionProvider = { freshClient.currentSession() },
                onUnauthorizedOrClosed = { false },
            ).take(4).toList()
        }
        assertTrue("Expected Connected event in $events", events.any { it is SseEvent.Connected })
        assertTrue("Expected Snapshot event in $events", events.any { it is SseEvent.Snapshot })
        assertTrue("Expected Approvals event in $events", events.any { it is SseEvent.Approvals })
        assertTrue("Expected HostLabels event in $events", events.any { it is SseEvent.HostLabels })

        // 6. Verify POST /api/v1/auth/logout clears session
        val logout = freshClient.logout()
        assertTrue("Expected logout success, got $logout", logout is ApiResult.Success)
        assertNull(store.loadSession())
    }

    private fun generateTotp(base32Secret: String, timeStepSeconds: Long = 30L, digits: Int = 6): String {
        val key = decodeBase32(base32Secret)
        val counter = (System.currentTimeMillis() / 1000L) / timeStepSeconds
        val data = ByteBuffer.allocate(8).putLong(counter).array()
        val mac = Mac.getInstance("HmacSHA1")
        mac.init(SecretKeySpec(key, "HmacSHA1"))
        val hash = mac.doFinal(data)
        val offset = hash[hash.size - 1].toInt() and 0x0F
        val binary =
            ((hash[offset].toInt() and 0x7F) shl 24) or
                ((hash[offset + 1].toInt() and 0xFF) shl 16) or
                ((hash[offset + 2].toInt() and 0xFF) shl 8) or
                (hash[offset + 3].toInt() and 0xFF)
        val otp = binary % 10.0.pow(digits).toInt()
        return otp.toString().padStart(digits, '0')
    }

    private fun decodeBase32(input: String): ByteArray {
        val alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
        val clean = input.uppercase().filter { it in alphabet }
        val out = ArrayList<Byte>(clean.length * 5 / 8)
        var buffer = 0
        var bitsLeft = 0
        for (c in clean) {
            buffer = (buffer shl 5) or alphabet.indexOf(c)
            bitsLeft += 5
            if (bitsLeft >= 8) {
                bitsLeft -= 8
                out.add(((buffer shr bitsLeft) and 0xFF).toByte())
            }
        }
        return out.toByteArray()
    }

    companion object {
        private const val DEV_URL = "https://localhost:18443"
        private const val DEV_USER = "admin"
        private const val DEV_PASSWORD = "dev-admin-password"
        private const val DEV_TOTP_SECRET = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"
    }
}
