package dev.koine.android.data.push

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import dev.koine.android.KoineApplication
import dev.koine.android.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * Handles Approve / Deny actions tapped directly from an approval notification.
 * Requires the device to be unlocked (enforced via `setAuthenticationRequired(true)` on API 31+
 * and checked via `KeyguardManager.isDeviceLocked` on API 29-30).
 * Always gives visible feedback if the decision could not be delivered or was already resolved.
 */
class ApprovalActionReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent) {
        val approvalId = intent.getStringExtra(EXTRA_APPROVAL_ID)?.takeIf { it.isNotBlank() } ?: return
        val approved = intent.getBooleanExtra(EXTRA_APPROVED, false)

        val keyguard = context.getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager
        if (keyguard.isDeviceLocked) {
            return
        }

        val app = context.applicationContext as? KoineApplication ?: return
        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val processor = ApprovalActionProcessor(
                    getCurrentSession = { app.httpClient.currentSession() },
                    restoreSession = { app.httpClient.restoreSession() },
                    decideApproval = { id, isApproved ->
                        app.httpClient.decideApproval(id, approved = isApproved, reason = null)
                    },
                    onCancelNotification = { id ->
                        KoineNotificationHelper.cancelApprovalNotification(context, id)
                    },
                    onShowAlreadyResolved = { id ->
                        KoineNotificationHelper.showApprovalActionFeedbackNotification(
                            context = context,
                            approvalId = id,
                            message = context.getString(R.string.notif_approval_already_resolved),
                        )
                    },
                    onShowTimedOut = { id ->
                        KoineNotificationHelper.showApprovalActionFeedbackNotification(
                            context = context,
                            approvalId = id,
                            message = context.getString(R.string.notif_approval_action_timeout),
                        )
                    },
                    onShowFailed = { id ->
                        KoineNotificationHelper.showApprovalActionFeedbackNotification(
                            context = context,
                            approvalId = id,
                            message = context.getString(R.string.notif_approval_action_failed),
                        )
                    },
                )
                processor.execute(approvalId, approved)
            } finally {
                pending.finish()
            }
        }
    }

    companion object {
        private const val EXTRA_APPROVAL_ID = "approval_id"
        private const val EXTRA_APPROVED = "approved"

        fun createIntent(context: Context, approvalId: String, approved: Boolean): Intent {
            return Intent(context, ApprovalActionReceiver::class.java).apply {
                putExtra(EXTRA_APPROVAL_ID, approvalId)
                putExtra(EXTRA_APPROVED, approved)
            }
        }
    }
}
