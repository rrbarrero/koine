package dev.koine.android.data.push

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * Handles Approve / Deny actions tapped directly from an approval notification.
 * Requires the device to be unlocked (enforced via `setAuthenticationRequired(true)` on API 31+
 * and checked via `KeyguardManager.isDeviceLocked` on API 29-30).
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
                val session = app.httpClient.currentSession()
                    ?: (app.httpClient.restoreSession() as? ApiResult.Success)?.value
                if (session != null) {
                    val res = app.httpClient.decideApproval(approvalId, approved = approved, reason = null)
                    if (res is ApiResult.Success || (res is ApiResult.Failure && res.error is ApiError.Conflict)) {
                        KoineNotificationHelper.cancelApprovalNotification(context, approvalId)
                    }
                }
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
