package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ConversationsActivityResponse
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Pure, testable processor for FCM push events.
 *
 * Contract:
 * - Never drops a notification silently on network/auth/timeout errors: shows a generic
 *   notification instead.
 * - Only stays silent when the live HTTP fetch SUCCEEDS and confirms the approval is no longer
 *   pending (or unread count is 0).
 * - Bounded by [timeoutMs] so callers inside `onMessageReceived` finish cleanly before Android
 *   freezes the process.
 */
internal class PushNotificationProcessor(
    private val getCurrentSession: () -> ActiveSession?,
    private val restoreSession: suspend () -> ApiResult<ActiveSession?>,
    private val fetchApprovals: suspend () -> ApiResult<List<ApprovalItem>>,
    private val fetchConversationsActivity: suspend () -> ApiResult<ConversationsActivityResponse>,
    private val onCancelApproval: (String) -> Unit,
    private val onShowApproval: (ApprovalItem) -> Unit,
    private val onConversations: (ConversationsActivityResponse) -> Unit,
    private val onShowGeneric: (channelId: String, tag: String?, notifId: Int) -> Unit,
    private val timeoutMs: Long = DEFAULT_TIMEOUT_MS,
) {
    suspend fun handleEvent(event: KoinePushEvent) {
        when (event) {
            is KoinePushEvent.ApprovalResolved -> {
                onCancelApproval(event.id)
            }

            is KoinePushEvent.Approval -> {
                val completed = withTimeoutOrNull(timeoutMs) {
                    handleApproval(event.id)
                    true
                }
                if (completed == null) {
                    showGenericApproval(event.id)
                }
            }

            is KoinePushEvent.Message -> {
                val completed = withTimeoutOrNull(timeoutMs) {
                    handleMessage()
                    true
                }
                if (completed == null) {
                    showGenericMessage()
                }
            }
        }
    }

    private suspend fun handleApproval(approvalId: String) {
        val session = resolveSession()
        if (session == null) {
            showGenericApproval(approvalId)
            return
        }
        when (val res = fetchApprovals()) {
            is ApiResult.Success -> {
                val match = res.value.firstOrNull { it.id == approvalId }
                if (match != null) {
                    onShowApproval(match)
                }
                // Request succeeded and approval is no longer pending -> stay silent.
            }
            is ApiResult.Failure -> {
                showGenericApproval(approvalId)
            }
        }
    }

    private suspend fun handleMessage() {
        val session = resolveSession()
        if (session == null) {
            showGenericMessage()
            return
        }
        when (val res = fetchConversationsActivity()) {
            is ApiResult.Success -> onConversations(res.value)
            is ApiResult.Failure -> {
                showGenericMessage()
            }
        }
    }

    private suspend fun resolveSession(): ActiveSession? {
        return getCurrentSession() ?: (restoreSession() as? ApiResult.Success)?.value
    }

    private fun showGenericApproval(approvalId: String) {
        onShowGeneric(
            KoineNotificationHelper.CHANNEL_APPROVALS,
            "approval:$approvalId",
            approvalId.hashCode(),
        )
    }

    private fun showGenericMessage() {
        onShowGeneric(
            KoineNotificationHelper.CHANNEL_MESSAGES,
            null,
            MessageNotifications.GENERIC_ID,
        )
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 8_000L
    }
}
