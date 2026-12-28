package dev.koine.android.data.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ApiResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Handles data-only FCM notifications (`{"v":"1","type":...,"id":...}`).
 * Never trusts payload text (none is sent); fetches live content from koined
 * synchronously inside [onMessageReceived] (bounded to 8s) so Android cannot
 * freeze the process mid-request, falling back to a generic private notification
 * on any auth, network, or timeout failure.
 */
class KoineFirebaseMessagingService : FirebaseMessagingService() {

    override fun onNewToken(token: String) {
        val app = application as? KoineApplication ?: return
        val deviceId = app.biometricDeviceStore.loadMetadata()?.deviceId ?: return
        runBlocking(Dispatchers.IO) {
            withTimeoutOrNull(PushNotificationProcessor.DEFAULT_TIMEOUT_MS) {
                val session = app.httpClient.currentSession()
                    ?: (app.httpClient.restoreSession() as? ApiResult.Success)?.value
                if (session != null) {
                    app.httpClient.setPushToken(deviceId, token)
                }
            }
        }
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val event = FcmPayloadParser.parse(message.data) ?: return
        val app = application as? KoineApplication ?: return

        val request = app.messageNotifications.beginFetch()
        val processor = PushNotificationProcessor(
            getCurrentSession = { app.httpClient.currentSession() },
            restoreSession = { app.httpClient.restoreSession() },
            fetchApprovals = { app.httpClient.fetchApprovals() },
            fetchConversationsActivity = { app.httpClient.fetchConversationsActivity() },
            onCancelApproval = { id ->
                KoineNotificationHelper.cancelApprovalNotification(this, id)
            },
            onShowApproval = { approval ->
                KoineNotificationHelper.showApprovalNotification(this, approval)
            },
            onConversations = { app.messageNotifications.reconcile(request, it, push = true) },
            onShowGeneric = { channelId, tag, notifId ->
                if (channelId == KoineNotificationHelper.CHANNEL_MESSAGES) {
                    app.messageNotifications.showGeneric(request)
                } else {
                    KoineNotificationHelper.showGenericNotification(this, channelId, tag, notifId)
                }
            },
        )

        runBlocking(Dispatchers.IO) {
            processor.handleEvent(event)
        }
    }
}
