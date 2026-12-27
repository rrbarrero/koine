package dev.koine.android.data.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ApiResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

/**
 * Handles data-only FCM notifications (`{"v":"1","type":...,"id":...}`).
 * Never trusts payload text (none is sent); fetches live content from koined
 * using the active session, or shows a generic private notification if logged out.
 */
class KoineFirebaseMessagingService : FirebaseMessagingService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    override fun onNewToken(token: String) {
        val app = application as? KoineApplication ?: return
        val deviceId = app.biometricDeviceStore.loadMetadata()?.deviceId ?: return
        scope.launch {
            val session = app.httpClient.currentSession()
                ?: (app.httpClient.restoreSession() as? ApiResult.Success)?.value
            if (session != null) {
                app.httpClient.setPushToken(deviceId, token)
            }
        }
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val event = FcmPayloadParser.parse(message.data) ?: return
        val app = application as? KoineApplication ?: return

        when (event) {
            is KoinePushEvent.ApprovalResolved -> {
                KoineNotificationHelper.cancelApprovalNotification(this, event.id)
            }

            is KoinePushEvent.Approval -> {
                scope.launch {
                    val session = app.httpClient.currentSession()
                        ?: (app.httpClient.restoreSession() as? ApiResult.Success)?.value
                    if (session == null) {
                        KoineNotificationHelper.showGenericNotification(
                            this@KoineFirebaseMessagingService,
                            KoineNotificationHelper.CHANNEL_APPROVALS,
                            tag = "approval:${event.id}",
                            notifId = event.id.hashCode(),
                        )
                        return@launch
                    }
                    val approvals = (app.httpClient.fetchApprovals() as? ApiResult.Success)?.value
                    val match = approvals?.firstOrNull { it.id == event.id }
                    if (match != null) {
                        KoineNotificationHelper.showApprovalNotification(
                            this@KoineFirebaseMessagingService,
                            match,
                        )
                    }
                }
            }

            is KoinePushEvent.Message -> {
                scope.launch {
                    val session = app.httpClient.currentSession()
                        ?: (app.httpClient.restoreSession() as? ApiResult.Success)?.value
                    if (session == null) {
                        KoineNotificationHelper.showGenericNotification(
                            this@KoineFirebaseMessagingService,
                            KoineNotificationHelper.CHANNEL_MESSAGES,
                            tag = null,
                            notifId = 42001,
                        )
                        return@launch
                    }
                    val activity = (app.httpClient.fetchConversationsActivity() as? ApiResult.Success)?.value
                    val totalUnread = (activity?.agents?.sumOf { it.unread } ?: 0) +
                        (activity?.groups?.sumOf { it.unread } ?: 0)
                    if (totalUnread > 0) {
                        KoineNotificationHelper.showMessageUnreadNotification(
                            this@KoineFirebaseMessagingService,
                            totalUnread,
                        )
                    }
                }
            }
        }
    }
}
