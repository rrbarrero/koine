package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.UnansweredListResponse
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.model.WaitingListResponse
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
    private val fetchProposals: suspend () -> ApiResult<ProposalsOverview> = {
        ApiResult.Failure(ApiError.NotFound("unused"))
    },
    private val fetchWaiting: suspend () -> ApiResult<WaitingListResponse> = {
        ApiResult.Failure(ApiError.NotFound("unused"))
    },
    private val fetchUnanswered: suspend () -> ApiResult<UnansweredListResponse> = {
        ApiResult.Failure(ApiError.NotFound("unused"))
    },
    private val onCancelApproval: (String) -> Unit,
    private val onShowApproval: (ApprovalItem) -> Unit,
    private val onConversations: (ConversationsActivityResponse) -> Unit,
    private val onShowProposal: (Proposal) -> Unit = {},
    private val onShowWaiting: (WaitingAlert) -> Unit = {},
    private val onCancelWaiting: (String) -> Unit = {},
    private val onShowUnanswered: (UnansweredConfirmation) -> Unit = {},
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

            is KoinePushEvent.Proposal -> {
                val completed = withTimeoutOrNull(timeoutMs) {
                    handleProposal(event.id)
                    true
                }
                if (completed == null) {
                    showGenericProposal(event.id)
                }
            }

            is KoinePushEvent.WaitingResolved -> {
                onCancelWaiting(event.id)
            }

            is KoinePushEvent.Waiting -> {
                val completed = withTimeoutOrNull(timeoutMs) {
                    handleWaiting(event.id)
                    true
                }
                if (completed == null) {
                    showGenericWaiting(event.id)
                }
            }

            is KoinePushEvent.Unanswered -> {
                val completed = withTimeoutOrNull(timeoutMs) {
                    handleUnanswered(event.id)
                    true
                }
                if (completed == null) {
                    showGenericUnanswered(event.id)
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

    private suspend fun handleProposal(proposalId: String) {
        val session = resolveSession()
        if (session == null) {
            showGenericProposal(proposalId)
            return
        }
        when (val res = fetchProposals()) {
            is ApiResult.Success -> {
                val match = res.value.open.firstOrNull { it.id == proposalId }
                if (match != null) {
                    onShowProposal(match)
                }
                // Already decided or expired -> stay silent.
            }
            is ApiResult.Failure -> {
                showGenericProposal(proposalId)
            }
        }
    }

    private suspend fun handleWaiting(waitingId: String) {
        val session = resolveSession()
        if (session == null) {
            showGenericWaiting(waitingId)
            return
        }
        when (val res = fetchWaiting()) {
            is ApiResult.Success -> {
                val match = res.value.waiting.firstOrNull { it.id == waitingId }
                if (match != null && !match.quiet) {
                    onShowWaiting(match)
                }
                // Already resolved or quiet -> stay silent.
            }
            is ApiResult.Failure -> {
                showGenericWaiting(waitingId)
            }
        }
    }

    private suspend fun handleUnanswered(unansweredId: String) {
        val session = resolveSession()
        if (session == null) {
            showGenericUnanswered(unansweredId)
            return
        }
        when (val res = fetchUnanswered()) {
            is ApiResult.Success -> {
                val match = res.value.unanswered.firstOrNull { it.id == unansweredId }
                if (match != null) {
                    onShowUnanswered(match)
                }
                // Already resolved or dismissed -> stay silent.
            }
            is ApiResult.Failure -> {
                showGenericUnanswered(unansweredId)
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

    private fun showGenericProposal(proposalId: String) {
        onShowGeneric(
            KoineNotificationHelper.CHANNEL_PROPOSALS,
            KoineNotificationHelper.proposalTag(proposalId),
            proposalId.hashCode(),
        )
    }

    private fun showGenericWaiting(waitingId: String) {
        onShowGeneric(
            KoineNotificationHelper.CHANNEL_WAITING,
            KoineNotificationHelper.waitingTag(waitingId),
            waitingId.hashCode(),
        )
    }

    private fun showGenericUnanswered(unansweredId: String) {
        onShowGeneric(
            KoineNotificationHelper.CHANNEL_UNANSWERED,
            KoineNotificationHelper.unansweredTag(unansweredId),
            unansweredId.hashCode(),
        )
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 8_000L
    }
}
