package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import kotlinx.coroutines.withTimeoutOrNull

enum class ApprovalActionOutcome {
    Decided,
    AlreadyResolved,
    TimedOut,
    Failed,
}

/**
 * Pure, testable processor for Approve / Deny actions tapped from an approval notification.
 */
internal class ApprovalActionProcessor(
    private val getCurrentSession: () -> ActiveSession?,
    private val restoreSession: suspend () -> ApiResult<ActiveSession?>,
    private val decideApproval: suspend (id: String, approved: Boolean) -> ApiResult<Unit>,
    private val onCancelNotification: (String) -> Unit,
    private val onShowAlreadyResolved: (String) -> Unit,
    private val onShowTimedOut: (String) -> Unit,
    private val onShowFailed: (String) -> Unit,
    private val timeoutMs: Long = DEFAULT_TIMEOUT_MS,
) {
    suspend fun execute(approvalId: String, approved: Boolean): ApprovalActionOutcome {
        val outcome = withTimeoutOrNull(timeoutMs) {
            val session = getCurrentSession()
                ?: (restoreSession() as? ApiResult.Success)?.value
            if (session == null) {
                return@withTimeoutOrNull ApprovalActionOutcome.Failed
            }
            when (val res = decideApproval(approvalId, approved)) {
                is ApiResult.Success -> ApprovalActionOutcome.Decided
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Conflict) {
                        ApprovalActionOutcome.AlreadyResolved
                    } else {
                        ApprovalActionOutcome.Failed
                    }
                }
            }
        } ?: ApprovalActionOutcome.TimedOut

        when (outcome) {
            ApprovalActionOutcome.Decided -> onCancelNotification(approvalId)
            ApprovalActionOutcome.AlreadyResolved -> onShowAlreadyResolved(approvalId)
            ApprovalActionOutcome.TimedOut -> onShowTimedOut(approvalId)
            ApprovalActionOutcome.Failed -> onShowFailed(approvalId)
        }
        return outcome
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 8_000L
    }
}
