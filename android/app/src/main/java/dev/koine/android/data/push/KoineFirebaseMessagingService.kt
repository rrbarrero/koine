package dev.koine.android.data.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import dev.koine.android.KoineApplication
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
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
            fetchProposals = { app.httpClient.fetchProposals() },
            fetchWaiting = { app.httpClient.fetchWaiting() },
            fetchUnanswered = { app.httpClient.fetchUnanswered() },
            onCancelApproval = { id ->
                KoineNotificationHelper.cancelApprovalNotification(this, id)
            },
            onShowApproval = { approval ->
                KoineNotificationHelper.showApprovalNotification(this, approval)
            },
            onConversations = { activity ->
                val previews = fetchUnreadPreviews(app, activity)
                app.messageNotifications.reconcile(request, activity, push = true, previews = previews)
            },
            onShowProposal = { proposal ->
                KoineNotificationHelper.showProposalNotification(this, proposal)
            },
            onShowWaiting = { alert ->
                KoineNotificationHelper.showWaitingNotification(this, alert)
            },
            onCancelWaiting = { id ->
                KoineNotificationHelper.cancelWaitingNotification(this, id)
            },
            onShowUnanswered = { item ->
                KoineNotificationHelper.showUnansweredNotification(this, item)
            },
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

    /**
     * Fetches the latest unread messages via read-only GET endpoints (which never mark
     * conversations as read) so the notification can render MessagingStyle previews.
     */
    private fun fetchUnreadPreviews(
        app: KoineApplication,
        activity: ConversationsActivityResponse,
    ): Map<String, List<NotificationMessageLine>> = runBlocking(Dispatchers.IO) {
        val result = mutableMapOf<String, List<NotificationMessageLine>>()
        withTimeoutOrNull(3_000L) {
            val unreadAgents = activity.agents.filter { it.unread > 0 }.take(3)
            for (agent in unreadAgents) {
                val target = ChatTarget.Agent(agent.peer)
                val res = app.httpClient.fetchAgentConversation(agent.peer)
                if (res is ApiResult.Success) {
                    val lines = MessageNotificationContent.buildPreviewLines(
                        messages = res.value.messages,
                        unreadCount = agent.unread,
                        fallbackSender = agent.peer.substringAfter(':'),
                        fallbackText = agent.lastText,
                        fallbackAtIso = agent.lastAt,
                    )
                    if (lines.isNotEmpty()) result[target.key] = lines
                }
            }
            val unreadGroups = activity.groups.filter { it.unread > 0 }.take(3)
            for (group in unreadGroups) {
                val target = ChatTarget.Group(group.groupId, group.namespace, group.name)
                val res = app.httpClient.fetchGroupConversation(group.groupId)
                if (res is ApiResult.Success) {
                    val lines = MessageNotificationContent.buildPreviewLines(
                        messages = res.value.messages,
                        unreadCount = group.unread,
                        fallbackSender = group.lastFrom?.substringAfter(':') ?: group.name,
                        fallbackText = group.lastText,
                        fallbackAtIso = group.lastAt,
                    )
                    if (lines.isNotEmpty()) result[target.key] = lines
                }
            }
        }
        result
    }
}
