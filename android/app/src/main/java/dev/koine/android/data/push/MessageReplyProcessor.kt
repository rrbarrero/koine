package dev.koine.android.data.push

import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupSendResponse
import kotlinx.coroutines.withTimeoutOrNull
import java.time.Instant

internal data class NotificationMessageLine(
    val senderName: String,
    val text: String,
    val timestampMs: Long,
)

internal object MessageNotificationContent {
    const val MAX_MESSAGES = 5
    const val MAX_TEXT_CHARS = 240

    fun trimMessageText(raw: String, maxChars: Int = MAX_TEXT_CHARS): String {
        val collapsed = raw.trim().replace(Regex("\\s+"), " ")
        if (collapsed.length <= maxChars) return collapsed
        return collapsed.take((maxChars - 1).coerceAtLeast(1)).trimEnd() + "…"
    }

    /**
     * Selects the latest unread incoming messages for a notification's MessagingStyle,
     * oldest-first, trimmed to [maxChars]. Falls back to [fallbackText] when the thread
     * could not be fetched or has no received messages.
     */
    fun buildPreviewLines(
        messages: List<ChatMessage>,
        unreadCount: Int,
        fallbackSender: String,
        fallbackText: String?,
        fallbackAtIso: String,
        maxMessages: Int = MAX_MESSAGES,
        maxChars: Int = MAX_TEXT_CHARS,
        nowMs: Long = System.currentTimeMillis(),
    ): List<NotificationMessageLine> {
        val limit = unreadCount.coerceIn(1, maxMessages)
        val incoming = messages
            .filter { !it.isSent && it.text.isNotBlank() }
            .takeLast(limit)

        if (incoming.isNotEmpty()) {
            return incoming.map { msg ->
                val sender = msg.from.substringAfter(':', msg.from)
                    .ifBlank { fallbackSender }
                NotificationMessageLine(
                    senderName = sender,
                    text = trimMessageText(msg.text, maxChars),
                    timestampMs = parseTimestampMs(msg.at, nowMs),
                )
            }
        }

        val fallback = fallbackText?.let { trimMessageText(it, maxChars) }?.takeIf { it.isNotEmpty() }
            ?: return emptyList()
        return listOf(
            NotificationMessageLine(
                senderName = fallbackSender,
                text = fallback,
                timestampMs = parseTimestampMs(fallbackAtIso, nowMs),
            ),
        )
    }

    private fun parseTimestampMs(iso: String, fallbackMs: Long): Long {
        if (iso.isBlank()) return fallbackMs
        return runCatching { Instant.parse(iso).toEpochMilli() }.getOrDefault(fallbackMs)
    }
}

internal enum class ReplyFailureKind {
    SessionExpired,
    AgentOffline,
    UnresolvedMention,
    UncertainDelivery,
    Rejected,
}

internal sealed interface ReplyOutcome {
    data object Sent : ReplyOutcome
    data class Failed(val kind: ReplyFailureKind, val detail: String = "") : ReplyOutcome
}

/**
 * Pure, testable processor for RemoteInput replies sent from a message notification.
 *
 * Guarantees:
 * - Never auto-retries a send (prevents duplicate messages).
 * - Distinguishes confirmed failure (e.g. offline agent / 409 / 400 / 401) from uncertain
 *   delivery (network error / timeout where the server may have already received the POST).
 * - Marks the chat as read after a confirmed send.
 */
internal class MessageReplyProcessor(
    private val getCurrentSession: () -> ActiveSession?,
    private val restoreSession: suspend () -> ApiResult<ActiveSession?>,
    private val fetchGroups: suspend () -> ApiResult<List<GroupInfo>>,
    private val getCards: () -> Map<String, AgentCard>,
    private val fetchCards: suspend () -> ApiResult<Map<String, AgentCard>> = {
        ApiResult.Success(getCards())
    },
    private val sendAgentMessage: suspend (agentIdentity: String, text: String) -> ApiResult<ChatMessage>,
    private val sendGroupMessage: suspend (groupId: String, text: String, toMemberIds: List<String>) -> ApiResult<GroupSendResponse>,
    private val markAgentRead: suspend (agentIdentity: String) -> ApiResult<Unit>,
    private val markGroupRead: suspend (groupId: String) -> ApiResult<Unit>,
    private val onSent: (ChatTarget, String) -> Unit,
    private val onFailed: (ChatTarget, String, ReplyFailureKind, String) -> Unit,
    private val timeoutMs: Long = DEFAULT_TIMEOUT_MS,
) {
    suspend fun execute(target: ChatTarget, rawText: String): ReplyOutcome {
        val text = rawText.trim()
        if (text.isEmpty()) {
            return ReplyOutcome.Failed(ReplyFailureKind.Rejected)
        }

        val outcome = withTimeoutOrNull(timeoutMs) {
            val session = getCurrentSession()
                ?: (restoreSession() as? ApiResult.Success)?.value
            if (session == null) {
                return@withTimeoutOrNull ReplyOutcome.Failed(ReplyFailureKind.SessionExpired)
            }

            when (target) {
                is ChatTarget.Agent -> {
                    when (val res = sendAgentMessage(target.identity, text)) {
                        is ApiResult.Success -> {
                            markAgentRead(target.identity)
                            ReplyOutcome.Sent
                        }
                        is ApiResult.Failure -> mapFailure(res.error)
                    }
                }
                is ChatTarget.Group -> {
                    when (val resolved = resolveGroupRecipients(target, text)) {
                        is RecipientResolution.Failure -> resolved.outcome
                        is RecipientResolution.Ready -> {
                            when (val res = sendGroupMessage(target.groupId, text, resolved.toMembers)) {
                                is ApiResult.Success -> {
                                    markGroupRead(target.groupId)
                                    ReplyOutcome.Sent
                                }
                                is ApiResult.Failure -> mapFailure(res.error)
                            }
                        }
                    }
                }
            }
        } ?: ReplyOutcome.Failed(ReplyFailureKind.UncertainDelivery)

        when (outcome) {
            ReplyOutcome.Sent -> onSent(target, text)
            is ReplyOutcome.Failed -> onFailed(target, text, outcome.kind, outcome.detail)
        }
        return outcome
    }

    private sealed interface RecipientResolution {
        data class Ready(val toMembers: List<String>) : RecipientResolution
        data class Failure(val outcome: ReplyOutcome.Failed) : RecipientResolution
    }

    private suspend fun resolveGroupRecipients(
        target: ChatTarget.Group,
        text: String,
    ): RecipientResolution {
        val mentions = ChatLogic.extractMentions(text)
        if (mentions.isEmpty()) return RecipientResolution.Ready(emptyList())

        val groupsRes = fetchGroups()
        val groups = when (groupsRes) {
            is ApiResult.Success -> groupsRes.value
            is ApiResult.Failure -> return RecipientResolution.Failure(
                mapMentionLookupFailure(groupsRes.error),
            )
        }
        val group = groups.firstOrNull { it.id == target.groupId }
            ?: return RecipientResolution.Failure(
                ReplyOutcome.Failed(ReplyFailureKind.UnresolvedMention),
            )

        if (!group.mentionsChoose) {
            return RecipientResolution.Ready(emptyList())
        }

        var cards = getCards()
        if (cards.isEmpty() || ChatLogic.unresolvedMentions(group, cards, text).isNotEmpty()) {
            when (val fetched = fetchCards()) {
                is ApiResult.Success -> cards = fetched.value
                is ApiResult.Failure -> {
                    if (ChatLogic.unresolvedMentions(group, cards, text).isNotEmpty()) {
                        return RecipientResolution.Failure(
                            mapMentionLookupFailure(fetched.error),
                        )
                    }
                }
            }
        }

        val unresolved = ChatLogic.unresolvedMentions(group, cards, text)
        val resolved = ChatLogic.mentionedMembers(group, cards, text)
        if (unresolved.isNotEmpty() || resolved.isEmpty()) {
            return RecipientResolution.Failure(
                ReplyOutcome.Failed(
                    ReplyFailureKind.UnresolvedMention,
                    unresolved.joinToString(", ") { "@$it" },
                ),
            )
        }
        return RecipientResolution.Ready(resolved)
    }

    private fun mapMentionLookupFailure(error: ApiError): ReplyOutcome.Failed {
        return when (error) {
            is ApiError.Unauthorized,
            is ApiError.CsrfInvalid,
            -> ReplyOutcome.Failed(ReplyFailureKind.SessionExpired)
            else -> ReplyOutcome.Failed(ReplyFailureKind.UnresolvedMention)
        }
    }

    private fun mapFailure(error: ApiError): ReplyOutcome.Failed {
        return when (error) {
            is ApiError.Unauthorized -> ReplyOutcome.Failed(ReplyFailureKind.SessionExpired)
            is ApiError.Conflict -> ReplyOutcome.Failed(ReplyFailureKind.AgentOffline, error.message)
            is ApiError.Network -> ReplyOutcome.Failed(ReplyFailureKind.UncertainDelivery, error.message)
            is ApiError.BrokerUnavailable -> ReplyOutcome.Failed(ReplyFailureKind.UncertainDelivery, error.message)
            is ApiError.RateLimited -> ReplyOutcome.Failed(ReplyFailureKind.Rejected, error.message)
            is ApiError.BadRequest -> ReplyOutcome.Failed(ReplyFailureKind.Rejected, error.message)
            is ApiError.NotFound -> ReplyOutcome.Failed(ReplyFailureKind.Rejected, error.message)
            is ApiError.PayloadTooLarge -> ReplyOutcome.Failed(ReplyFailureKind.Rejected, error.message)
            is ApiError.CsrfInvalid -> ReplyOutcome.Failed(ReplyFailureKind.SessionExpired, error.message)
            is ApiError.Http -> {
                if (error.code >= 500) {
                    ReplyOutcome.Failed(ReplyFailureKind.UncertainDelivery, error.message)
                } else {
                    ReplyOutcome.Failed(ReplyFailureKind.Rejected, error.message)
                }
            }
        }
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 12_000L
    }
}
