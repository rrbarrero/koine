package dev.koine.android.data.network

import dev.koine.android.BuildConfig
import dev.koine.android.data.auth.SessionProvider
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalDecisionRequest
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ApproveProposalRequest
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ConversationResponse
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.CreateDeviceRequest
import dev.koine.android.data.model.CreateDeviceResponse
import dev.koine.android.data.model.CreateGroupRequest
import dev.koine.android.data.model.DeviceLoginRequest
import dev.koine.android.data.model.DevicesListResponse
import dev.koine.android.data.model.ErrorResponse
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupSendResponse
import dev.koine.android.data.model.KeepNormsRequest
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.approvals.ApprovalPolicy
import dev.koine.android.data.approvals.SetManagedRequest
import dev.koine.android.data.approvals.UnseenResponse
import dev.koine.android.data.files.BusFilesResponse
import dev.koine.android.data.files.DeleteFilesRequest
import dev.koine.android.data.files.DeleteFilesResponse
import dev.koine.android.data.groups.GroupSessionsResponse
import dev.koine.android.data.groups.OpenGroupRequest
import dev.koine.android.data.groups.OpenGroupResponse
import dev.koine.android.data.launch.FrequentChange
import dev.koine.android.data.launch.FrequentSessions
import dev.koine.android.data.record.ClearRequest
import dev.koine.android.data.record.ClearResponse
import dev.koine.android.data.record.FixRequest
import dev.koine.android.data.record.RecordFilter
import dev.koine.android.data.record.RecordReaders
import dev.koine.android.data.record.RequestRecord
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LoginRequest
import dev.koine.android.data.model.LoginResponse
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.model.MessageContextResponse
import dev.koine.android.data.model.NamespaceRecord
import dev.koine.android.data.model.Norm
import dev.koine.android.data.model.NormsOverview
import dev.koine.android.data.model.PendingAttachment
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.PushTokenRequest
import dev.koine.android.data.model.RejectProposalRequest
import dev.koine.android.data.model.RewordNormRequest
import dev.koine.android.data.model.SessionResponse
import dev.koine.android.data.model.SetRoleRequest
import dev.koine.android.data.model.ShownNorm
import dev.koine.android.data.model.StarredListResponse
import dev.koine.android.data.model.StartSessionRequest
import dev.koine.android.data.pictures.ChosenPicture
import dev.koine.android.data.pictures.Pictures
import dev.koine.android.data.model.TotpRequest
import dev.koine.android.data.model.UnansweredListResponse
import dev.koine.android.data.model.WaitingListResponse
import dev.koine.android.data.norms.NormChange
import dev.koine.android.data.storage.SessionStorage
import java.io.File
import java.io.IOException
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.security.SecureRandom
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response

interface KoineApi {
    suspend fun fetchApprovals(): ApiResult<List<ApprovalItem>>
    suspend fun decideApproval(
        id: String,
        approved: Boolean,
        reason: String? = null,
        whole: Boolean = false,
        answers: Map<String, String> = emptyMap(),
    ): ApiResult<Unit>
    suspend fun fetchConversationsActivity(): ApiResult<ConversationsActivityResponse>
    suspend fun fetchGroups(): ApiResult<List<GroupInfo>>
    suspend fun fetchNamespaces(): ApiResult<List<NamespaceRecord>>
    suspend fun createGroup(namespace: String, name: String, description: String): ApiResult<Unit>
    suspend fun addGroupMember(groupId: String, agentId: String): ApiResult<Unit>
    suspend fun removeGroupMember(groupId: String, agentId: String): ApiResult<Unit>
    suspend fun deleteGroup(groupId: String): ApiResult<Unit>
    suspend fun fetchAgentConversation(agentIdentity: String): ApiResult<ConversationResponse>
    suspend fun fetchGroupConversation(groupId: String): ApiResult<ConversationResponse>
    suspend fun sendAgentMessage(
        agentIdentity: String,
        text: String,
        attachments: List<PendingAttachment> = emptyList(),
    ): ApiResult<ChatMessage>
    suspend fun sendGroupMessage(
        groupId: String,
        text: String,
        attachments: List<PendingAttachment> = emptyList(),
        toMemberIds: List<String> = emptyList(),
    ): ApiResult<GroupSendResponse>
    suspend fun markAgentConversationRead(agentIdentity: String): ApiResult<Unit>
    suspend fun markGroupConversationRead(groupId: String): ApiResult<Unit>
    suspend fun addFavorite(kind: String, id: String): ApiResult<Unit>
    suspend fun removeFavorite(kind: String, id: String): ApiResult<Unit>
    suspend fun fetchStarred(kind: String? = null, id: String? = null): ApiResult<StarredListResponse>
    suspend fun starMessage(peer: String, direction: String, id: String): ApiResult<Unit>
    suspend fun unstarMessage(peer: String, direction: String, id: String): ApiResult<Unit>
    suspend fun putQuestionAway(peer: String, id: String): ApiResult<Unit>
    suspend fun fetchMessageContext(peer: String, direction: String, id: String): ApiResult<MessageContextResponse>
    suspend fun fetchProposals(): ApiResult<ProposalsOverview>
    suspend fun approveProposal(
        id: String,
        version: String,
        changes: List<ProposalChange>? = null,
    ): ApiResult<Unit>
    suspend fun rejectProposal(id: String, reason: String = ""): ApiResult<Unit>
    suspend fun setAgentRole(agentId: String, role: String, notify: Boolean): ApiResult<Unit>
    suspend fun fetchNorms(): ApiResult<NormsOverview>

    /** The norm as it was saved, when the change adds one. */
    suspend fun changeNorms(change: NormChange): ApiResult<Norm?>
    suspend fun fetchWaiting(): ApiResult<WaitingListResponse>
    suspend fun hideWaiting(id: String): ApiResult<Unit>
    suspend fun closeLauncherSession(launcherId: String, name: String): ApiResult<Unit>
    suspend fun fetchRequests(filter: RecordFilter): ApiResult<RequestRecord>
    suspend fun clearRequests(clear: ClearRequest): ApiResult<ClearResponse>
    suspend fun undoClearRequests(id: String): ApiResult<Unit>
    suspend fun fixRequests(fix: FixRequest): ApiResult<Unit>
    suspend fun fetchRecordReaders(): ApiResult<RecordReaders>
    suspend fun removeRecordReader(agent: String): ApiResult<Unit>
    suspend fun fetchApprovalPolicy(agent: String): ApiResult<ApprovalPolicy>
    suspend fun setApprovalManaged(agent: String, managed: Boolean): ApiResult<Unit>
    suspend fun fetchUnseen(): ApiResult<UnseenResponse>
    suspend fun hideUnseen(agent: String): ApiResult<Unit>
    suspend fun fetchBusFiles(): ApiResult<BusFilesResponse>
    suspend fun deleteBusFiles(keys: List<String>): ApiResult<DeleteFilesResponse>
    suspend fun fetchGroupSessions(groupId: String): ApiResult<GroupSessionsResponse>
    suspend fun openGroupSessions(groupId: String, request: OpenGroupRequest): ApiResult<OpenGroupResponse>
    suspend fun fetchPictures(): ApiResult<Pictures>
    /** Null: the agent's own again. */
    suspend fun setPicture(agent: String, emoji: String?): ApiResult<Unit>
    suspend fun wakeLauncherSession(launcherId: String, name: String): ApiResult<ChatMessage>

    suspend fun fetchUnanswered(): ApiResult<UnansweredListResponse>
    suspend fun retryUnanswered(id: String): ApiResult<Unit>
    suspend fun dismissUnanswered(id: String): ApiResult<Unit>
    suspend fun downloadAttachment(key: String, destFile: File): ApiResult<File>
    suspend fun fetchAdminAgents(): ApiResult<List<AdminAgentRecord>>
    suspend fun createDevice(name: String): ApiResult<CreateDeviceResponse>
    suspend fun listDevices(): ApiResult<DevicesListResponse>
    suspend fun revokeDevice(deviceId: String): ApiResult<Unit>
    suspend fun setPushToken(deviceId: String, fcmToken: String): ApiResult<Unit>
    suspend fun clearPushToken(deviceId: String): ApiResult<Unit>
    suspend fun fetchLaunchers(): ApiResult<List<LauncherInfo>>
    suspend fun fetchFrequent(): ApiResult<FrequentSessions>
    suspend fun changeFrequent(change: FrequentChange): ApiResult<Unit>
    suspend fun startLauncherSession(
        launcherId: String,
        client: String,
        project: String,
        firstMessage: String? = null,
    ): ApiResult<ChatMessage>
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

    override suspend fun loginWithDevice(
        serverUrl: String,
        deviceId: String,
        secret: String,
    ): ApiResult<ActiveSession> {
        val normalized = normalizeServerUrl(serverUrl)
            ?: return ApiResult.Failure(ApiError.BadRequest("Invalid HTTPS URL"))

        val body = KoineJson.encodeToString(DeviceLoginRequest(deviceId = deviceId, secret = secret))
            .toRequestBody(JSON_MEDIA_TYPE)
        val request = Request.Builder()
            .url("$normalized/api/v1/auth/device")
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
        whole: Boolean,
        answers: Map<String, String>,
    ): ApiResult<Unit> {
        val trimmedReason = reason?.trim()?.takeIf { it.isNotEmpty() }?.let { truncateUtf8(it, MAX_REASON_BYTES) }
        val payload = KoineJson.encodeToString(
            ApprovalDecisionRequest(
                approved = approved,
                reason = trimmedReason,
                whole = approved && whole,
                answers = if (approved) answers else emptyMap(),
            ),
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

    override suspend fun fetchConversationsActivity(): ApiResult<ConversationsActivityResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/conversations")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<ConversationsActivityResponse>(rawBody)
        }
    }

    override suspend fun fetchGroups(): ApiResult<List<GroupInfo>> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/groups")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<List<GroupInfo>>(rawBody)
        }
    }

    override suspend fun fetchNamespaces(): ApiResult<List<NamespaceRecord>> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/namespaces")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<List<NamespaceRecord>>(rawBody)
        }
    }

    override suspend fun createGroup(
        namespace: String,
        name: String,
        description: String,
    ): ApiResult<Unit> {
        val payload = KoineJson.encodeToString(
            CreateGroupRequest(
                namespace = namespace,
                name = name,
                description = description,
            ),
        )
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/groups")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun addGroupMember(groupId: String, agentId: String): ApiResult<Unit> {
        val encodedGroup = encodePathSegment(groupId)
        val encodedAgent = encodePathSegment(agentId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/groups/$encodedGroup/members/$encodedAgent")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun removeGroupMember(groupId: String, agentId: String): ApiResult<Unit> {
        val encodedGroup = encodePathSegment(groupId)
        val encodedAgent = encodePathSegment(agentId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/groups/$encodedGroup/members/$encodedAgent")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun deleteGroup(groupId: String): ApiResult<Unit> {
        val encodedGroup = encodePathSegment(groupId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/groups/$encodedGroup")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun fetchAgentConversation(agentIdentity: String): ApiResult<ConversationResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val encoded = encodePathSegment(agentIdentity)
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/conversations/$encoded")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<ConversationResponse>(rawBody)
        }
    }

    override suspend fun fetchGroupConversation(groupId: String): ApiResult<ConversationResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val encoded = encodePathSegment(groupId)
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/groups/$encoded/conversation")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<ConversationResponse>(rawBody)
        }
    }

    override suspend fun sendAgentMessage(
        agentIdentity: String,
        text: String,
        attachments: List<PendingAttachment>,
    ): ApiResult<ChatMessage> {
        val encoded = encodePathSegment(agentIdentity)
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                val multipart = buildMultipart(text, attachments, emptyList())
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/conversations/$encoded")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(multipart)
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<ChatMessage>(rawBody) },
        )
    }

    override suspend fun sendGroupMessage(
        groupId: String,
        text: String,
        attachments: List<PendingAttachment>,
        toMemberIds: List<String>,
    ): ApiResult<GroupSendResponse> {
        val encoded = encodePathSegment(groupId)
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                val multipart = buildMultipart(text, attachments, toMemberIds)
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/groups/$encoded/messages")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(multipart)
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<GroupSendResponse>(rawBody) },
        )
    }

    override suspend fun markAgentConversationRead(agentIdentity: String): ApiResult<Unit> {
        val encoded = encodePathSegment(agentIdentity)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/conversations/$encoded/read")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun markGroupConversationRead(groupId: String): ApiResult<Unit> {
        val encoded = encodePathSegment(groupId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/groups/$encoded/conversation/read")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun addFavorite(kind: String, id: String): ApiResult<Unit> {
        val encodedKind = encodePathSegment(kind)
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/favorites/$encodedKind/$encodedId")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun removeFavorite(kind: String, id: String): ApiResult<Unit> {
        val encodedKind = encodePathSegment(kind)
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/favorites/$encodedKind/$encodedId")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun fetchStarred(kind: String?, id: String?): ApiResult<StarredListResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val url = if (!kind.isNullOrBlank() && !id.isNullOrBlank()) {
            val encodedKind = encodePathSegment(kind)
            val encodedId = encodePathSegment(id)
            "${session.serverUrl}/api/v1/admin/starred?kind=$encodedKind&id=$encodedId"
        } else {
            "${session.serverUrl}/api/v1/admin/starred"
        }
        val request = Request.Builder()
            .url(url)
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<StarredListResponse>(rawBody)
        }
    }

    override suspend fun starMessage(peer: String, direction: String, id: String): ApiResult<Unit> {
        val encodedPeer = encodePathSegment(peer)
        val encodedDirection = encodePathSegment(direction)
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/messages/$encodedPeer/$encodedDirection/$encodedId/star")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun unstarMessage(peer: String, direction: String, id: String): ApiResult<Unit> {
        val encodedPeer = encodePathSegment(peer)
        val encodedDirection = encodePathSegment(direction)
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/messages/$encodedPeer/$encodedDirection/$encodedId/star")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun putQuestionAway(peer: String, id: String): ApiResult<Unit> {
        val encodedPeer = encodePathSegment(peer)
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/messages/$encodedPeer/received/$encodedId/question")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun fetchMessageContext(
        peer: String,
        direction: String,
        id: String,
    ): ApiResult<MessageContextResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val encodedPeer = encodePathSegment(peer)
        val encodedDirection = encodePathSegment(direction)
        val encodedId = encodePathSegment(id)
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/messages/$encodedPeer/$encodedDirection/$encodedId/context")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<MessageContextResponse>(rawBody)
        }
    }

    override suspend fun fetchProposals(): ApiResult<ProposalsOverview> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/proposals")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<ProposalsOverview>(rawBody)
        }
    }

    override suspend fun approveProposal(
        id: String,
        version: String,
        changes: List<ProposalChange>?,
    ): ApiResult<Unit> {
        val encodedId = encodePathSegment(id)
        val payload = KoineJson.encodeToString(
            ApproveProposalRequest(version = version, changes = changes),
        )
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/proposals/$encodedId/approve")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun rejectProposal(id: String, reason: String): ApiResult<Unit> {
        val encodedId = encodePathSegment(id)
        val payload = KoineJson.encodeToString(RejectProposalRequest(reason = reason))
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/proposals/$encodedId/reject")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun setAgentRole(agentId: String, role: String, notify: Boolean): ApiResult<Unit> {
        val encodedId = encodePathSegment(agentId)
        val payload = KoineJson.encodeToString(SetRoleRequest(role = role, notify = notify))
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/agents/$encodedId/role")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun fetchNorms(): ApiResult<NormsOverview> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/norms")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<NormsOverview>(rawBody)
        }
    }

    override suspend fun changeNorms(change: NormChange): ApiResult<Norm?> =
        executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                val norms = "${session.serverUrl}/api/v1/admin/norms"
                val builder = Request.Builder()
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                when (change) {
                    is NormChange.Add -> builder.url(norms)
                        .post(KoineJson.encodeToString(change.request).toRequestBody(JSON_MEDIA_TYPE))
                    is NormChange.Reword -> builder.url("$norms/${encodePathSegment(change.id)}")
                        .put(KoineJson.encodeToString(RewordNormRequest(change.text)).toRequestBody(JSON_MEDIA_TYPE))
                    is NormChange.Delete -> builder.url("$norms/${encodePathSegment(change.id)}").delete()
                    is NormChange.Keep -> builder.url("$norms/confirm").post(
                        KoineJson.encodeToString(KeepNormsRequest(change.norms.map { ShownNorm(it.id, it.text) }))
                            .toRequestBody(JSON_MEDIA_TYPE),
                    )
                }.build()
            },
            parse = { _, rawBody ->
                if (rawBody.isBlank()) null else KoineJson.decodeFromString<Norm>(rawBody)
            },
        )

    override suspend fun fetchWaiting(): ApiResult<WaitingListResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/waiting")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<WaitingListResponse>(rawBody)
        }
    }

    override suspend fun hideWaiting(id: String): ApiResult<Unit> {
        val encoded = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/waiting/$encoded/hide")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun closeLauncherSession(launcherId: String, name: String): ApiResult<Unit> {
        val launcher = encodePathSegment(launcherId)
        val encodedName = encodePathSegment(name)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/launchers/$launcher/sessions/$encodedName")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun fetchRequests(filter: RecordFilter): ApiResult<RequestRecord> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val query = buildString {
            append("?rows=true&seen=true&days=${filter.period.days}")
            if (filter.period.cleared) append("&cleared=true")
            filter.agent?.let { append("&agent=${encodePathSegment(it)}") }
            filter.search.trim().ifEmpty { null }?.let { append("&q=${encodePathSegment(it)}") }
        }
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/confirmations$query")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<RequestRecord>(rawBody) }
    }

    override suspend fun clearRequests(clear: ClearRequest): ApiResult<ClearResponse> {
        val payload = KoineJson.encodeToString(clear)
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/confirmations/clear")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<ClearResponse>(rawBody) },
        )
    }

    override suspend fun undoClearRequests(id: String): ApiResult<Unit> =
        deleteConfirmations("clear/${encodePathSegment(id)}")

    override suspend fun removeRecordReader(agent: String): ApiResult<Unit> =
        deleteConfirmations("readers/${encodePathSegment(agent)}")

    private suspend fun deleteConfirmations(path: String): ApiResult<Unit> =
        executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/confirmations/$path")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }

    override suspend fun fixRequests(fix: FixRequest): ApiResult<Unit> {
        // The log of a long list may be several MB.
        val payload = withContext(Dispatchers.Default) { KoineJson.encodeToString(fix).toRequestBody(JSON_MEDIA_TYPE) }
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/confirmations/fix")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(payload)
                .build()
        }
    }

    override suspend fun fetchRecordReaders(): ApiResult<RecordReaders> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/confirmations/readers")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<RecordReaders>(rawBody) }
    }

    override suspend fun fetchApprovalPolicy(agent: String): ApiResult<ApprovalPolicy> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/approval-management/${encodePathSegment(agent)}")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<ApprovalPolicy>(rawBody) }
    }

    override suspend fun setApprovalManaged(agent: String, managed: Boolean): ApiResult<Unit> {
        val payload = KoineJson.encodeToString(SetManagedRequest(managed))
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/approval-management/${encodePathSegment(agent)}")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun fetchUnseen(): ApiResult<UnseenResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/confirmations/unseen")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<UnseenResponse>(rawBody) }
    }

    override suspend fun hideUnseen(agent: String): ApiResult<Unit> {
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/confirmations/unseen/${encodePathSegment(agent)}/hide")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun fetchBusFiles(): ApiResult<BusFilesResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/attachments")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<BusFilesResponse>(rawBody) }
    }

    override suspend fun deleteBusFiles(keys: List<String>): ApiResult<DeleteFilesResponse> {
        val payload = KoineJson.encodeToString(DeleteFilesRequest(keys))
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/attachments/delete")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<DeleteFilesResponse>(rawBody) },
        )
    }

    override suspend fun fetchGroupSessions(groupId: String): ApiResult<GroupSessionsResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/groups/${encodePathSegment(groupId)}/sessions")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<GroupSessionsResponse>(rawBody) }
    }

    override suspend fun openGroupSessions(groupId: String, request: OpenGroupRequest): ApiResult<OpenGroupResponse> {
        val payload = KoineJson.encodeToString(request)
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/groups/${encodePathSegment(groupId)}/sessions")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<OpenGroupResponse>(rawBody) },
        )
    }

    override suspend fun fetchPictures(): ApiResult<Pictures> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/pictures")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody -> KoineJson.decodeFromString<Pictures>(rawBody) }
    }

    override suspend fun setPicture(agent: String, emoji: String?): ApiResult<Unit> {
        val payload = KoineJson.encodeToString(ChosenPicture(emoji))
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/pictures/${encodePathSegment(agent)}")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun wakeLauncherSession(launcherId: String, name: String): ApiResult<ChatMessage> =
        executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/launchers/${encodePathSegment(launcherId)}/sessions/${encodePathSegment(name)}/wake")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(EMPTY_JSON_BODY)
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<ChatMessage>(rawBody) },
        )

    override suspend fun fetchUnanswered(): ApiResult<UnansweredListResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/confirmations/unanswered")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<UnansweredListResponse>(rawBody)
        }
    }

    override suspend fun retryUnanswered(id: String): ApiResult<Unit> {
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/confirmations/unanswered/$encodedId/retry")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun dismissUnanswered(id: String): ApiResult<Unit> {
        val encodedId = encodePathSegment(id)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/confirmations/unanswered/$encodedId/dismiss")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .post(EMPTY_JSON_BODY)
                .build()
        }
    }

    override suspend fun downloadAttachment(key: String, destFile: File): ApiResult<File> =
        withContext(Dispatchers.IO) {
            val session = activeSession ?: return@withContext ApiResult.Failure(ApiError.Unauthorized("No session"))
            val safeKey = key.trimStart('/').split('/').joinToString("/") { encodePathSegment(it) }
            val request = Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/operator/files/$safeKey")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .get()
                .build()
            try {
                awaitCall(standardClient.newCall(request)).use { response ->
                    if (!response.isSuccessful) {
                        val rawBody = response.body?.string().orEmpty()
                        return@withContext ApiResult.Failure(mapError(response, rawBody))
                    }
                    val stream = response.body?.byteStream()
                        ?: return@withContext ApiResult.Failure(ApiError.Http(response.code, "Empty body"))
                    destFile.parentFile?.mkdirs()
                    destFile.outputStream().use { out -> stream.copyTo(out) }
                    ApiResult.Success(destFile)
                }
            } catch (e: IOException) {
                ApiResult.Failure(ApiError.Network(e.message ?: "Network error"))
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                ApiResult.Failure(ApiError.Http(0, e.message ?: "Unexpected error"))
            }
        }

    override suspend fun fetchAdminAgents(): ApiResult<List<AdminAgentRecord>> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/agents")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<List<AdminAgentRecord>>(rawBody)
        }
    }

    override suspend fun createDevice(name: String): ApiResult<CreateDeviceResponse> {
        val payload = KoineJson.encodeToString(CreateDeviceRequest(name = name.trim().take(64)))
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/devices")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            },
            parse = { _, rawBody -> KoineJson.decodeFromString<CreateDeviceResponse>(rawBody) },
        )
    }

    override suspend fun listDevices(): ApiResult<DevicesListResponse> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/devices")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<DevicesListResponse>(rawBody)
        }
    }

    override suspend fun revokeDevice(deviceId: String): ApiResult<Unit> {
        val encoded = encodePathSegment(deviceId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/devices/$encoded")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun setPushToken(deviceId: String, fcmToken: String): ApiResult<Unit> {
        val encoded = encodePathSegment(deviceId)
        val payload = KoineJson.encodeToString(PushTokenRequest(fcmToken = fcmToken))
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/devices/$encoded/push")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun clearPushToken(deviceId: String): ApiResult<Unit> {
        val encoded = encodePathSegment(deviceId)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/devices/$encoded/push")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .delete()
                .build()
        }
    }

    override suspend fun fetchLaunchers(): ApiResult<List<LauncherInfo>> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/launchers")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<List<LauncherInfo>>(rawBody)
        }
    }

    override suspend fun fetchFrequent(): ApiResult<FrequentSessions> {
        val session = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/launchers/frequent")
            .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
            .get()
            .build()
        return execute(request) { _, rawBody ->
            KoineJson.decodeFromString<FrequentSessions>(rawBody)
        }
    }

    override suspend fun changeFrequent(change: FrequentChange): ApiResult<Unit> {
        val payload = KoineJson.encodeToString(change)
        return executeMutationWithCsrfRetry { session ->
            Request.Builder()
                .url("${session.serverUrl}/api/v1/admin/launchers/frequent")
                .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                .header(CSRF_HEADER, session.csrf)
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
        }
    }

    override suspend fun startLauncherSession(
        launcherId: String,
        client: String,
        project: String,
        firstMessage: String?,
    ): ApiResult<ChatMessage> {
        val encoded = encodePathSegment(launcherId)
        val trimmedFirst = firstMessage?.trim()?.takeIf { it.isNotEmpty() }
        val payload = KoineJson.encodeToString(
            StartSessionRequest(
                client = client,
                project = project,
                firstMessage = trimmedFirst,
            ),
        )
        return executeJsonMutationWithCsrfRetry(
            buildRequest = { session ->
                Request.Builder()
                    .url("${session.serverUrl}/api/v1/admin/launchers/$encoded/sessions")
                    .header("Cookie", "$SESSION_COOKIE=${session.cookie}")
                    .header(CSRF_HEADER, session.csrf)
                    .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            },
            parse = { _, rawBody ->
                KoineJson.decodeFromString<ChatMessage>(rawBody)
            },
        )
    }

    private fun buildMultipart(
        text: String,
        attachments: List<PendingAttachment>,
        toMemberIds: List<String>,
    ): MultipartBody {
        val builder = MultipartBody.Builder().setType(MultipartBody.FORM)
        builder.addFormDataPart("text", text)
        for (memberId in toMemberIds) {
            builder.addFormDataPart("to", memberId)
        }
        for (file in attachments.take(MAX_ATTACHMENTS)) {
            val mediaType = file.mimeType.toMediaTypeOrNull() ?: "application/octet-stream".toMediaType()
            builder.addFormDataPart("file", file.name, file.bytes.toRequestBody(mediaType))
        }
        return builder.build()
    }

    private suspend fun <T> executeJsonMutationWithCsrfRetry(
        buildRequest: (ActiveSession) -> Request,
        parse: (Response, String) -> T,
    ): ApiResult<T> {
        val current = activeSession ?: return ApiResult.Failure(ApiError.Unauthorized("No session"))
        val firstAttempt = execute(buildRequest(current), parse)
        if (firstAttempt is ApiResult.Failure && firstAttempt.error is ApiError.CsrfInvalid) {
            return when (val refreshed = refreshSession()) {
                is ApiResult.Success -> execute(buildRequest(refreshed.value), parse)
                is ApiResult.Failure -> refreshed
            }
        }
        return firstAttempt
    }

    private fun encodePathSegment(segment: String): String {
        return URLEncoder.encode(segment, StandardCharsets.UTF_8.name()).replace("+", "%20")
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

    private suspend fun awaitCall(call: Call): Response =
        suspendCancellableCoroutine { cont ->
            cont.invokeOnCancellation {
                call.cancel()
            }
            call.enqueue(
                object : Callback {
                    override fun onFailure(call: Call, e: IOException) {
                        if (cont.isActive) {
                            cont.resumeWithException(e)
                        }
                    }

                    override fun onResponse(call: Call, response: Response) {
                        if (cont.isActive) {
                            cont.resume(response)
                        } else {
                            response.close()
                        }
                    }
                },
            )
        }

    private suspend fun <T> execute(
        request: Request,
        parse: (Response, String) -> T,
    ): ApiResult<T> = withContext(Dispatchers.IO) {
        try {
            awaitCall(standardClient.newCall(request)).use { response ->
                val rawBody = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext ApiResult.Failure(mapError(response, rawBody))
                }
                ApiResult.Success(parse(response, rawBody))
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: IOException) {
            ApiResult.Failure(ApiError.Network(e.message ?: "Network error"))
        } catch (e: Exception) {
            ApiResult.Failure(ApiError.Http(0, e.message ?: "Unexpected error"))
        }
    }

    private suspend fun executeNoContent(request: Request): ApiResult<Unit> = withContext(Dispatchers.IO) {
        try {
            awaitCall(standardClient.newCall(request)).use { response ->
                val rawBody = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext ApiResult.Failure(mapError(response, rawBody))
                }
                ApiResult.Success(Unit)
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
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
            404 -> ApiError.NotFound(message)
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
            .followRedirects(false)
            .followSslRedirects(false)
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
        const val MAX_ATTACHMENTS = 10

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
