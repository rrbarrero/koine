package dev.koine.android.data

import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.model.PendingAttachment
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.push.FcmTokenHelper
import dev.koine.android.data.storage.SecureSessionStore
import kotlinx.coroutines.delay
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
import java.io.File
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

    @Test
    fun realAgentApprovalsAndChatsE2e(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e realAgentE2e true", args.getString("realAgentE2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val client = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        val loginRes = client.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = client.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        // 1. Approve `echo approve-me`
        val approveReq: ApprovalItem = withTimeout(25_000L) {
            var found: ApprovalItem? = null
            while (found == null) {
                val pending = (client.fetchApprovals() as ApiResult.Success).value
                found = pending.firstOrNull { it.summary.contains("approve-me") }
                if (found == null) delay(200)
            }
            found
        }
        val approveDecision = client.decideApproval(approveReq.id, approved = true, reason = null)
        assertTrue("Expected 204 approve, got $approveDecision", approveDecision is ApiResult.Success)

        // 2. Deny `echo deny-me` with reason
        val denyReq: ApprovalItem = withTimeout(25_000L) {
            var found: ApprovalItem? = null
            while (found == null) {
                val pending = (client.fetchApprovals() as ApiResult.Success).value
                found = pending.firstOrNull { it.summary.contains("deny-me") }
                if (found == null) delay(200)
            }
            found
        }
        val denyDecision = client.decideApproval(denyReq.id, approved = false, reason = "blocked by android")
        assertTrue("Expected 204 deny, got $denyDecision", denyDecision is ApiResult.Success)

        // 3. Send 1:1 text + attachment to default:e2e-alpha
        val attachment = PendingAttachment(
            uriString = "memory://android-note.txt",
            name = "android-note.txt",
            mimeType = "text/plain",
            bytes = "payload-from-android".toByteArray(),
        )
        val sendRes = client.sendAgentMessage(
            agentIdentity = "default:e2e-alpha",
            text = "Hola desde Android E2E",
            attachments = listOf(attachment),
        )
        assertTrue("Expected 201 sendAgentMessage, got $sendRes", sendRes is ApiResult.Success)

        // 4. Wait for agent's reply with attachment and download it
        val replyMsg: ChatMessage = withTimeout(25_000L) {
            var found: ChatMessage? = null
            while (found == null) {
                val conv = (client.fetchAgentConversation("default:e2e-alpha") as ApiResult.Success).value
                found = conv.messages.firstOrNull {
                    !it.isSent && it.text.contains("Respuesta desde alpha") && it.attachments.isNotEmpty()
                }
                if (found == null) delay(300)
            }
            found
        }
        val destFile = File(context.cacheDir, "e2e-downloaded-reply.txt")
        val dl = client.downloadAttachment(replyMsg.attachments.first().key, destFile)
        assertTrue("Expected attachment download success, got $dl", dl is ApiResult.Success)
        assertEquals("payload-from-agent", destFile.readText())

        // 5. Group chat with @alpha mention (mentions_only = true)
        val groups = (client.fetchGroups() as ApiResult.Success).value
        val group = groups.first { it.name == "e2e-group" }
        val cards = mapOf(
            "default:e2e-alpha" to AgentCard(id = "e2e-alpha", namespace = "default", alias = "alpha", online = true),
            "default:e2e-beta" to AgentCard(id = "e2e-beta", namespace = "default", alias = "beta", online = true),
        )
        val mentionText = "@alpha mensaje solo para alpha"
        val toIds = ChatLogic.mentionedMembers(group, cards, mentionText)
        assertEquals(listOf("e2e-alpha"), toIds)

        val groupSend = client.sendGroupMessage(
            groupId = group.id,
            text = mentionText,
            toMemberIds = toIds,
        )
        assertTrue("Expected 201 group send, got $groupSend", groupSend is ApiResult.Success)
        val sentPeers = (groupSend as ApiResult.Success).value.sent.map { it.peer }
        assertEquals(listOf("default:e2e-alpha"), sentPeers)

        client.logout()
    }

    @Test
    fun phase2DevicesAndPushE2e(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e phase2E2e true", args.getString("phase2E2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val adminClient = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        // 1. Admin logs in with password + real TOTP
        val loginRes = adminClient.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = adminClient.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        // 2. Enroll a new device via POST /api/v1/admin/devices
        val createdRes = adminClient.createDevice("Pixel-E2E")
        assertTrue("createDevice failed: $createdRes", createdRes is ApiResult.Success)
        val created = (createdRes as ApiResult.Success).value
        assertTrue(created.id.isNotBlank())
        assertTrue(created.secret.isNotBlank())

        // 3. Sign in with device credentials via POST /api/v1/auth/device
        val deviceClient = KoineHttpClient(storage = store, allowDevLocalhostTls = true)
        val devLogin = deviceClient.loginWithDevice(DEV_URL, created.id, created.secret)
        assertTrue("loginWithDevice failed: $devLogin", devLogin is ApiResult.Success)

        // 4. Register FCM token via PUT /api/v1/admin/devices/{id}/push
        val pushRes = deviceClient.setPushToken(created.id, "e2e-fcm-token-123456")
        assertTrue("setPushToken failed: $pushRes", pushRes is ApiResult.Success)

        // 5. List devices and verify current == true and push == true
        val listRes = deviceClient.listDevices()
        assertTrue("listDevices failed: $listRes", listRes is ApiResult.Success)
        val selfDevice = (listRes as ApiResult.Success).value.devices.firstOrNull { it.id == created.id }
        assertNotNull("Enrolled device missing from listDevices", selfDevice)
        assertTrue("Expected current=true", selfDevice!!.current)
        assertTrue("Expected push=true", selfDevice.push)

        // 6. Verify live SSE connects with device session
        val sse = KoineSseClient(deviceClient.sseClient)
        val sseEvents = withTimeout(10_000L) {
            sse.streamEvents(
                sessionProvider = { deviceClient.currentSession() },
                onUnauthorizedOrClosed = { false },
            ).take(2).toList()
        }
        assertTrue("Expected Connected event on device SSE", sseEvents.any { it is SseEvent.Connected })

        // 7. Revoke device via DELETE /api/v1/admin/devices/{id}
        val revokeRes = deviceClient.revokeDevice(created.id)
        assertTrue("revokeDevice failed: $revokeRes", revokeRes is ApiResult.Success)

        // 8. Verify revoked device session and device login both return 401 Unauthorized
        val sessionAfterRevoke = deviceClient.refreshSession()
        assertTrue(
            "Expected Unauthorized after revoke, got $sessionAfterRevoke",
            sessionAfterRevoke is ApiResult.Failure &&
                sessionAfterRevoke.error is dev.koine.android.data.model.ApiError.Unauthorized,
        )
        val loginAfterRevoke = deviceClient.loginWithDevice(DEV_URL, created.id, created.secret)
        assertTrue(
            "Expected Unauthorized on loginWithDevice after revoke, got $loginAfterRevoke",
            loginAfterRevoke is ApiResult.Failure &&
                loginAfterRevoke.error is dev.koine.android.data.model.ApiError.Unauthorized,
        )
    }

    @Test
    fun registerRealFcmTokenOnEmulator(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e fcmSetup true", args.getString("fcmSetup") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val adminClient = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        val loginRes = adminClient.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = adminClient.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        val createdRes = adminClient.createDevice("Emulator-FCM")
        assertTrue("createDevice failed: $createdRes", createdRes is ApiResult.Success)
        val created = (createdRes as ApiResult.Success).value
        assertTrue("Expected push_available=true on dev koined", created.pushAvailable)

        val deviceClient = KoineHttpClient(storage = store, allowDevLocalhostTls = true)
        val devLogin = deviceClient.loginWithDevice(DEV_URL, created.id, created.secret)
        assertTrue("loginWithDevice failed: $devLogin", devLogin is ApiResult.Success)

        val fcmToken = FcmTokenHelper.fetchTokenOrNull(context)
        assertNotNull("Failed to obtain real FCM token on emulator", fcmToken)

        val pushRes = deviceClient.setPushToken(created.id, fcmToken!!)
        assertTrue("setPushToken failed: $pushRes", pushRes is ApiResult.Success)

        val dir = context.getExternalFilesDir(null) ?: context.filesDir
        File(dir, "fcm_device_id.txt").writeText(created.id)
    }

    @Test
    fun groupsCrudAndQuotaReadE2e(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e groupsE2e true", args.getString("groupsE2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val client = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        val loginRes = client.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = client.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        // 1. Namespaces
        val nsRes = client.fetchNamespaces()
        assertTrue("fetchNamespaces failed: $nsRes", nsRes is ApiResult.Success)
        val namespaces = (nsRes as ApiResult.Success).value
        assertTrue("Expected at least 1 namespace", namespaces.isNotEmpty())
        val ns = namespaces.first().name

        // 2. Admin agents (checks quota_override_until parsing)
        val agentsRes = client.fetchAdminAgents()
        assertTrue("fetchAdminAgents failed: $agentsRes", agentsRes is ApiResult.Success)
        val agents = (agentsRes as ApiResult.Success).value
        val candidateAgent = agents.firstOrNull { it.namespace == ns && it.enabled && it.agentId != "operator" }

        // 3. Create group (201), duplicate (409), invalid name (400)
        val groupName = "e2e-grp-${System.currentTimeMillis() % 100000}"
        val groupId = "$ns:$groupName"
        val createRes = client.createGroup(ns, groupName, "E2E test group")
        assertTrue("createGroup failed: $createRes", createRes is ApiResult.Success)

        val dupRes = client.createGroup(ns, groupName, "dup")
        assertTrue(
            "Expected Conflict on duplicate group, got $dupRes",
            dupRes is ApiResult.Failure && dupRes.error is dev.koine.android.data.model.ApiError.Conflict,
        )

        val invalidRes = client.createGroup(ns, "Invalid Name!", "")
        assertTrue(
            "Expected BadRequest on invalid group name, got $invalidRes",
            invalidRes is ApiResult.Failure && invalidRes.error is dev.koine.android.data.model.ApiError.BadRequest,
        )

        // 4. Reload GET /groups and verify presence
        val groupsAfterCreate = (client.fetchGroups() as ApiResult.Success).value
        assertTrue("Created group missing", groupsAfterCreate.any { it.id == groupId })

        // 5. Add & remove real agent member if present
        if (candidateAgent != null) {
            val addRes = client.addGroupMember(groupId, candidateAgent.agentId)
            assertTrue("addGroupMember failed: $addRes", addRes is ApiResult.Success)
            val groupsWithMember = (client.fetchGroups() as ApiResult.Success).value
            val createdGroup = groupsWithMember.first { it.id == groupId }
            assertTrue("Member missing after PUT", candidateAgent.agentId in createdGroup.members)

            val remRes = client.removeGroupMember(groupId, candidateAgent.agentId)
            assertTrue("removeGroupMember failed: $remRes", remRes is ApiResult.Success)
            val groupsAfterRemove = (client.fetchGroups() as ApiResult.Success).value
            val updatedGroup = groupsAfterRemove.first { it.id == groupId }
            assertTrue("Member still present after DELETE", candidateAgent.agentId !in updatedGroup.members)
        }

        // 6. Delete group (204) and verify 404 on second delete
        val delRes = client.deleteGroup(groupId)
        assertTrue("deleteGroup failed: $delRes", delRes is ApiResult.Success)

        val delAgain = client.deleteGroup(groupId)
        assertTrue(
            "Expected NotFound on second delete, got $delAgain",
            delAgain is ApiResult.Failure && delAgain.error is dev.koine.android.data.model.ApiError.NotFound,
        )

        val groupsAfterDelete = (client.fetchGroups() as ApiResult.Success).value
        assertTrue("Deleted group still present", groupsAfterDelete.none { it.id == groupId })
    }

    @Test
    fun chatsRecencyAndFavoritesE2e(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e favoritesE2e true", args.getString("favoritesE2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val client = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        val loginRes = client.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = client.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        val ns = (client.fetchNamespaces() as ApiResult.Success).value.first().name
        val groupName = "e2e-fav-${System.currentTimeMillis() % 100000}"
        val groupId = "$ns:$groupName"
        assertTrue(client.createGroup(ns, groupName, "Fav E2E") is ApiResult.Success)

        // 1. Conversations includes non-null favorites list on koined-chats-recency
        val convBefore = (client.fetchConversationsActivity() as ApiResult.Success).value
        assertNotNull("Expected favorites field in /conversations", convBefore.favorites)

        // 2. PUT favorite (idempotent 204)
        assertTrue(client.addFavorite("group", groupId) is ApiResult.Success)
        assertTrue(client.addFavorite("group", groupId) is ApiResult.Success)
        val convWithFav = (client.fetchConversationsActivity() as ApiResult.Success).value
        assertTrue(
            "Expected group in favorites",
            convWithFav.favorites.orEmpty().any { it.kind == "group" && it.id == groupId },
        )

        // 3. PUT unknown favorite -> 404
        val missingRes = client.addFavorite("group", "$ns:does-not-exist-999")
        assertTrue(
            "Expected NotFound on missing favorite, got $missingRes",
            missingRes is ApiResult.Failure && missingRes.error is dev.koine.android.data.model.ApiError.NotFound,
        )

        // 4. DELETE favorite (idempotent 204)
        assertTrue(client.removeFavorite("group", groupId) is ApiResult.Success)
        assertTrue(client.removeFavorite("group", groupId) is ApiResult.Success)
        val convAfter = (client.fetchConversationsActivity() as ApiResult.Success).value
        assertTrue(
            "Expected group removed from favorites",
            convAfter.favorites.orEmpty().none { it.kind == "group" && it.id == groupId },
        )

        // Clean up group
        assertTrue(client.deleteGroup(groupId) is ApiResult.Success)
    }

    @Test
    fun legacyConversationsWithoutFavoritesE2e(): Unit = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue("Pass -e legacyFavE2e true", args.getString("legacyFavE2e") == "true")

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val store = SecureSessionStore(context)
        store.clearSessionKeepServerUrl()
        val client = KoineHttpClient(storage = store, allowDevLocalhostTls = true)

        val loginRes = client.login(DEV_URL, DEV_USER, DEV_PASSWORD) as ApiResult.Success
        val ticket = (loginRes.value as LoginStepResult.RequireCode).ticket
        val totpRes = client.verifyTotp(DEV_URL, ticket, generateTotp(DEV_TOTP_SECRET))
        assertTrue("TOTP failed: $totpRes", totpRes is ApiResult.Success)

        val conv = (client.fetchConversationsActivity() as ApiResult.Success).value
        assertNull("Expected null favorites on legacy koined v0.26.0", conv.favorites)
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
