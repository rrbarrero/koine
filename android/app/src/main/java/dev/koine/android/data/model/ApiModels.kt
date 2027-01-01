package dev.koine.android.data.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

val KoineJson: Json = Json {
    ignoreUnknownKeys = true
    isLenient = true
    explicitNulls = false
}

@Serializable
data class LoginRequest(
    val username: String,
    val password: String,
)

@Serializable
data class LoginResponse(
    val step: String,
    val ticket: String = "",
    val secret: String? = null,
    val uri: String? = null,
    val qr: String? = null,
)

@Serializable
data class TotpRequest(
    val ticket: String,
    val code: String,
)

@Serializable
data class SessionResponse(
    val username: String,
    val csrf: String,
    @SerialName("expires_at")
    val expiresAt: String,
    @SerialName("recovery_codes")
    val recoveryCodes: List<String>? = null,
    @SerialName("recovery_left")
    val recoveryLeft: Int? = null,
)

@Serializable
data class ErrorResponse(
    val error: String = "",
)

@Serializable
data class ApprovalItem(
    val id: String,
    val agent: String,
    val conversation: String = "",
    val tool: String = "",
    val summary: String = "",
    val truncated: Boolean = false,
    val cwd: String = "",
    @SerialName("expires_at")
    val expiresAt: String,
    /** The whole text, when [summary] is not all of it. Never stored nor logged. */
    val detail: String? = null,
    /** Never stored nor logged. */
    val questions: List<ApprovalQuestion> = emptyList(),
    /** It waits in its terminal too, since then. */
    @SerialName("asked_at")
    val askedAt: String? = null,
    /** Not to be announced before then. */
    @SerialName("ring_at")
    val ringAt: String? = null,
)

@Serializable
data class ApprovalQuestion(
    val question: String,
    val options: List<ApprovalOption> = emptyList(),
    val multiple: Boolean = false,
)

@Serializable
data class ApprovalOption(
    val label: String,
    val description: String = "",
)

@Serializable
data class ApprovalDecisionRequest(
    val approved: Boolean,
    val reason: String? = null,
    /** The whole `detail` was on screen. */
    val whole: Boolean = false,
    val answers: Map<String, String> = emptyMap(),
)

@Serializable
data class QuotaWindow(
    val id: String,
    val label: String? = null,
    val remaining: Double = 0.0,
    @SerialName("resets_at")
    val resetsAt: String? = null,
    @SerialName("window_secs")
    val windowSecs: Long? = null,
    val disabled: Boolean = false,
    @SerialName("other_model")
    val otherModel: Boolean = false,
)

@Serializable
data class AgentQuota(
    val source: String = "",
    val plan: String? = null,
    @SerialName("measured_at")
    val measuredAt: String = "",
    val windows: List<QuotaWindow> = emptyList(),
)

@Serializable
data class QuotaPause(
    val since: String = "",
    val until: String? = null,
    val windows: List<String> = emptyList(),
)

@Serializable
data class AgentCard(
    val id: String,
    val namespace: String = "default",
    val kind: String = "generic",
    val host: String = "",
    val cwd: String = "",
    val description: String = "",
    val online: Boolean = false,
    val since: String = "",
    val alias: String? = null,
    val version: String? = null,
    val approvals: List<String> = emptyList(),
    val watches: List<String> = emptyList(),
    /** Whether its koine gives it the norms of its groups. */
    val norms: Boolean = false,
    val quota: AgentQuota? = null,
    @SerialName("quota_pause")
    val quotaPause: QuotaPause? = null,
) {
    val identity: String
        get() = "$namespace:$id"

    val displayName: String
        get() = alias?.takeIf { it.isNotBlank() } ?: id
}

@Serializable
data class RemovedCard(
    val id: String,
)

@Serializable
data class HostLabel(
    val host: String,
    val label: String,
    @SerialName("updated_at")
    val updatedAt: String? = null,
)

@Serializable
data class FavoriteItem(
    val kind: String,
    val id: String,
) {
    val key: String
        get() = "$kind:$id"
}

@Serializable
data class ConversationsActivityResponse(
    val agents: List<AgentConversationSummary> = emptyList(),
    val groups: List<GroupConversationSummary> = emptyList(),
    val favorites: List<FavoriteItem>? = null,
)

@Serializable
data class AskedQuestion(
    val at: String = "",
    val from: String = "",
    val text: String = "",
)

@Serializable
data class AgentConversationSummary(
    val peer: String,
    @SerialName("last_at")
    val lastAt: String = "",
    val unread: Int = 0,
    @SerialName("last_text")
    val lastText: String? = null,
    @SerialName("last_direction")
    val lastDirection: String? = null,
    @SerialName("last_from")
    val lastFrom: String? = null,
    @SerialName("last_files")
    val lastFiles: Int = 0,
    /** How many of its messages wait for an answer, and the first of them. */
    val questions: Int = 0,
    val asked: AskedQuestion? = null,
)

@Serializable
data class GroupConversationSummary(
    val namespace: String = "default",
    val name: String,
    @SerialName("last_at")
    val lastAt: String = "",
    val unread: Int = 0,
    @SerialName("last_text")
    val lastText: String? = null,
    @SerialName("last_direction")
    val lastDirection: String? = null,
    @SerialName("last_from")
    val lastFrom: String? = null,
    @SerialName("last_files")
    val lastFiles: Int = 0,
    /** How many of its messages wait for an answer, and the first of them. */
    val questions: Int = 0,
    val asked: AskedQuestion? = null,
) {
    val groupId: String
        get() = "$namespace:$name"
}

@Serializable
data class MessageAttachment(
    val key: String,
    val name: String,
    val size: Long = 0,
    val sha256: String = "",
    val available: Boolean = true,
)

@Serializable
data class ChatMessage(
    val id: String,
    val peer: String = "",
    val direction: String = "received",
    val from: String = "",
    val to: String = "",
    val text: String = "",
    val attachments: List<MessageAttachment> = emptyList(),
    @SerialName("in_reply_to")
    val inReplyTo: String? = null,
    val at: String = "",
    val by: String? = null,
    val verified: String? = null,
    val group: String? = null,
    val fyi: Boolean = false,
    val peers: List<String> = emptyList(),
    @SerialName("starred_at")
    val starredAt: String? = null,
    @SerialName("gap_before")
    val gapBefore: Boolean = false,
    val truncated: Boolean = false,
    /** It waits for the operator's answer. */
    val question: Boolean = false,
) {
    val isSent: Boolean
        get() = direction == "sent"

    val isStarred: Boolean
        get() = !starredAt.isNullOrBlank()
}

@Serializable
data class StarredListResponse(
    val limit: Int = 500,
    val messages: List<ChatMessage> = emptyList(),
)

@Serializable
data class MessageContextResponse(
    val attachments: Boolean = false,
    val messages: List<ChatMessage> = emptyList(),
    @SerialName("more_before")
    val moreBefore: Boolean = false,
    @SerialName("more_after")
    val moreAfter: Boolean = false,
)

@Serializable
data class StarChangeEvent(
    val peer: String? = null,
    val direction: String? = null,
    val id: String? = null,
    val group: String? = null,
    @SerialName("starred_at")
    val starredAt: String? = null,
    val reload: Boolean = false,
)

@Serializable
data class ConversationResponse(
    val attachments: Boolean = false,
    val messages: List<ChatMessage> = emptyList(),
)

@Serializable
data class GroupMode(
    @SerialName("mentions_only")
    val mentionsOnly: Boolean? = null,
)

@Serializable
data class GroupInfo(
    val id: String,
    val namespace: String = "default",
    val name: String,
    val alias: String? = null,
    val description: String = "",
    val members: List<String> = emptyList(),
    val mode: GroupMode? = null,
) {
    val displayName: String
        get() = alias?.takeIf { it.isNotBlank() } ?: name

    val mentionsChoose: Boolean
        get() = mode?.mentionsOnly != false
}

@Serializable
data class GroupSendResponse(
    @SerialName("message_id")
    val messageId: String,
    val sent: List<ChatMessage> = emptyList(),
    val offline: List<String> = emptyList(),
)

@Serializable
data class AdminAgentRecord(
    val id: String,
    val namespace: String = "default",
    @SerialName("agent_id")
    val agentId: String = "",
    val enabled: Boolean = true,
    val machine: String? = null,
    @SerialName("created_at")
    val createdAt: String? = null,
    @SerialName("quota_override_until")
    val quotaOverrideUntil: String? = null,
)

@Serializable
data class NamespaceRecord(
    val name: String,
    val description: String = "",
    @SerialName("created_at")
    val createdAt: String? = null,
    @SerialName("enabled_agents")
    val enabledAgents: Int = 0,
)

@Serializable
data class CreateGroupRequest(
    val namespace: String,
    val name: String,
    val description: String = "",
)

@Serializable
data class CreateDeviceRequest(
    val name: String,
)

@Serializable
data class CreateDeviceResponse(
    val id: String,
    val name: String,
    val secret: String,
    @SerialName("push_available")
    val pushAvailable: Boolean = false,
)

@Serializable
data class DeviceLoginRequest(
    @SerialName("device_id")
    val deviceId: String,
    val secret: String,
)

@Serializable
data class DeviceRecord(
    val id: String,
    val name: String,
    val username: String = "",
    @SerialName("created_at")
    val createdAt: String = "",
    @SerialName("last_used_at")
    val lastUsedAt: String? = null,
    val push: Boolean = false,
    val current: Boolean = false,
)

@Serializable
data class DevicesListResponse(
    @SerialName("push_available")
    val pushAvailable: Boolean = false,
    val devices: List<DeviceRecord> = emptyList(),
)

@Serializable
data class PushTokenRequest(
    @SerialName("fcm_token")
    val fcmToken: String,
)

@Serializable
data class LauncherSession(
    val name: String,
    val client: String = "",
    val project: String = "",
    @SerialName("started_at")
    val startedAt: String = "",
)

@Serializable
data class LauncherInfo(
    val id: String,
    val host: String = "",
    val version: String? = null,
    val os: String? = null,
    val arch: String? = null,
    val clients: List<String> = emptyList(),
    val projects: List<String> = emptyList(),
    val sessions: List<LauncherSession> = emptyList(),
    val terminal: String? = null,
    /** What it does beyond that, such as `wake`. */
    val features: List<String> = emptyList(),
)

@Serializable
data class StartSessionRequest(
    val client: String,
    val project: String,
    @SerialName("first_message")
    val firstMessage: String? = null,
)

@Serializable
data class ProposalOpenTask(
    val id: String = "",
    val title: String = "",
)

@Serializable
data class ProposalSnapshot(
    val problem: String? = null,
    val description: String? = null,
    @SerialName("shown_name")
    val shownName: String? = null,
    val members: List<String>? = null,
    val coordinator: String? = null,
    val substitute: String? = null,
    @SerialName("open_tasks")
    val openTasks: List<ProposalOpenTask>? = null,
    val role: String? = null,
    /** The words of the norm, in a change to one. */
    val norm: String? = null,
)

@Serializable
data class ProposalItem(
    val kind: String = "",
    val agent: String = "",
    val role: String = "",
    val group: String = "",
    val description: String = "",
    @SerialName("shown_name")
    val shownName: String = "",
    val members: List<String> = emptyList(),
    val text: String = "",
    /** The id of the norm it changes or deletes. */
    val norm: String = "",
    /** All the norms of the group now. */
    val norms: List<Norm> = emptyList(),
    val before: ProposalSnapshot = ProposalSnapshot(),
    val now: ProposalSnapshot = ProposalSnapshot(),
    val others: Boolean = false,
    @SerialName("out_of_date")
    val outOfDate: Boolean = false,
)

@Serializable
data class ProposalChange(
    val kind: String,
    val agent: String? = null,
    val role: String? = null,
    val group: String? = null,
    val description: String? = null,
    @SerialName("shown_name")
    val shownName: String? = null,
    val members: List<String>? = null,
    val norm: String? = null,
    val text: String? = null,
)

/** A short rule that the agents of a group follow. In a proposal only `id` and `text` come. */
@Serializable
data class Norm(
    val id: String,
    val text: String = "",
    @SerialName("created_at")
    val createdAt: String = "",
    @SerialName("confirmed_at")
    val confirmedAt: String = "",
    @SerialName("confirmed_by")
    val confirmedBy: String = "",
    val source: String? = null,
    @SerialName("from_agent")
    val fromAgent: String? = null,
)

@Serializable
data class GroupNorms(
    val group: String,
    val norms: List<Norm> = emptyList(),
)

@Serializable
data class NormsOverview(
    val groups: List<GroupNorms> = emptyList(),
    val review: List<String> = emptyList(),
    @SerialName("max_norms")
    val maxNorms: Int,
    @SerialName("max_length")
    val maxLength: Int,
    @SerialName("stale_days")
    val staleDays: Int,
) {
    fun of(group: String): List<Norm> = groups.find { it.group == group }?.norms.orEmpty()
}

@Serializable
data class AddNormRequest(
    val group: String,
    val text: String,
    val replaces: String? = null,
    val source: String? = null,
    @SerialName("from_agent")
    val fromAgent: String? = null,
)

@Serializable
data class RewordNormRequest(val text: String)

@Serializable
data class ShownNorm(val id: String, val text: String)

@Serializable
data class KeepNormsRequest(val norms: List<ShownNorm>)

@Serializable
data class Proposal(
    val id: String,
    val agent: String = "",
    val state: String = "",
    val reason: String = "",
    val items: List<ProposalItem> = emptyList(),
    @SerialName("created_at")
    val createdAt: String = "",
    @SerialName("expires_at")
    val expiresAt: String? = null,
    @SerialName("out_of_date")
    val outOfDate: Boolean = false,
    val version: String = "",
    val edited: List<ProposalChange>? = null,
    val note: String? = null,
    @SerialName("decided_at")
    val decidedAt: String? = null,
    @SerialName("decided_by")
    val decidedBy: String? = null,
)

@Serializable
data class RoleRecord(
    val agent: String,
    val role: String = "",
    @SerialName("updated_at")
    val updatedAt: String = "",
    @SerialName("updated_by")
    val updatedBy: String = "",
)

@Serializable
data class ProposalsOverview(
    val open: List<Proposal> = emptyList(),
    val decided: List<Proposal> = emptyList(),
    val roles: List<RoleRecord> = emptyList(),
)

@Serializable
data class ApproveProposalRequest(
    val version: String,
    val changes: List<ProposalChange>? = null,
)

@Serializable
data class RejectProposalRequest(
    val reason: String,
)

@Serializable
data class SetRoleRequest(
    val role: String,
    val notify: Boolean,
)

@Serializable
data class WaitingAlert(
    val agent: String,
    val id: String,
    val kind: String = "",
    val since: String = "",
    val tool: String? = null,
    val command: String? = null,
    val count: Int = 0,
    val quiet: Boolean = false,
    val approved: Boolean = false,
    val hidden: Boolean = false,
    /** Of a `stopped` one: the session still open where koine stopped. */
    val session: WaitingSession? = null,
) {
    /** Whether it is marked and counted; the others are only told where the agent is. */
    val calls: Boolean
        get() = !quiet && !hidden
}

@Serializable
data class WaitingSession(
    val launcher: String,
    val name: String,
    val host: String = "",
)

@Serializable
data class WaitingListResponse(
    val waiting: List<WaitingAlert> = emptyList(),
)

@Serializable
data class UnansweredConfirmation(
    val id: String,
    val agent: String,
    val at: String = "",
    @SerialName("expired_at")
    val expiredAt: String = "",
    val client: String = "",
    val host: String = "",
    val cwd: String = "",
    val tool: String = "",
    val command: String = "",
    val group: String = "",
    @SerialName("not_run")
    val notRun: Boolean = false,
    @SerialName("retried_at")
    val retriedAt: String? = null,
    val again: String? = null,
)

@Serializable
data class UnansweredListResponse(
    val total: Int = 0,
    val unanswered: List<UnansweredConfirmation> = emptyList(),
)

sealed interface ChatTarget {
    val key: String
    val favoriteKind: String
    val favoriteId: String

    data class Agent(val identity: String) : ChatTarget {
        override val key: String get() = "agent:$identity"
        override val favoriteKind: String get() = "agent"
        override val favoriteId: String get() = identity
    }

    data class Group(val groupId: String, val namespace: String, val name: String) : ChatTarget {
        override val key: String get() = "group:$groupId"
        override val favoriteKind: String get() = "group"
        override val favoriteId: String get() = groupId
    }
}

data class PendingAttachment(
    val uriString: String,
    val name: String,
    val mimeType: String,
    val bytes: ByteArray,
)

data class FailedOutgoingMessage(
    val localId: String,
    val target: ChatTarget,
    val text: String,
    val attachments: List<PendingAttachment>,
    val errorMessage: String,
    val createdAtIso: String,
)

data class ActiveSession(
    val serverUrl: String,
    val username: String,
    val cookie: String,
    val csrf: String,
    val expiresAt: String,
)

sealed interface LoginStepResult {
    data class RequireCode(val ticket: String) : LoginStepResult
    data object RequireEnrollInWeb : LoginStepResult
}

sealed interface ApiError {
    data class Unauthorized(val message: String) : ApiError
    data class CsrfInvalid(val message: String) : ApiError
    data class NotFound(val message: String) : ApiError
    data class Conflict(val message: String) : ApiError
    data class BadRequest(val message: String) : ApiError
    data class PayloadTooLarge(val message: String) : ApiError
    data class RateLimited(val retryAfterSeconds: Int, val message: String) : ApiError
    data class BrokerUnavailable(val message: String) : ApiError
    data class Network(val message: String) : ApiError
    data class Http(val code: Int, val message: String) : ApiError
}

sealed interface ApiResult<out T> {
    data class Success<T>(val value: T) : ApiResult<T>
    data class Failure(val error: ApiError) : ApiResult<Nothing>
}
