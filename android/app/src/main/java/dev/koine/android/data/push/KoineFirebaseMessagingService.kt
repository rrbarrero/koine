package dev.koine.android.data.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatTarget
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
                    val unreadAgents = activity?.agents?.filter { it.unread > 0 }.orEmpty()
                    val unreadGroups = activity?.groups?.filter { it.unread > 0 }.orEmpty()
                    val totalUnread = unreadAgents.sumOf { it.unread } + unreadGroups.sumOf { it.unread }
                    if (totalUnread > 0) {
                        val latestAgent = unreadAgents.maxByOrNull { it.lastAt }
                        val latestGroup = unreadGroups.maxByOrNull { it.lastAt }
                        val target: ChatTarget? = when {
                            latestAgent != null && latestGroup != null -> {
                                if (latestGroup.lastAt >= latestAgent.lastAt) {
                                    ChatTarget.Group(latestGroup.groupId, latestGroup.namespace, latestGroup.name)
                                } else {
                                    ChatTarget.Agent(latestAgent.peer)
                                }
                            }
                            latestGroup != null -> ChatTarget.Group(
                                latestGroup.groupId,
                                latestGroup.namespace,
                                latestGroup.name,
                            )
                            latestAgent != null -> ChatTarget.Agent(latestAgent.peer)
                            else -> null
                        }
                        KoineNotificationHelper.showMessageUnreadNotification(
                            this@KoineFirebaseMessagingService,
                            totalUnread,
                            targetChat = target,
                        )
                    }
                }
            }
        }
    }
}
