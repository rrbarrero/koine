package dev.koine.android.data.push

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.app.RemoteInput
import dev.koine.android.KoineApplication
import dev.koine.android.R
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatTarget
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * Handles inline RemoteInput replies from message notifications (agents and groups).
 * Requires the device to be unlocked (`setAuthenticationRequired(true)` on API 31+
 * and `KeyguardManager.isDeviceLocked` check on API 29-30).
 * Never persists or logs message text.
 */
class MessageReplyReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent) {
        val target = parseTarget(intent) ?: return
        val replyText = RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(KEY_REPLY_TEXT)
            ?.toString()
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
            ?: return

        val keyguard = context.getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager
        if (keyguard.isDeviceLocked) {
            return
        }

        val app = context.applicationContext as? KoineApplication ?: return
        app.messageNotifications.beginReply(target.key)

        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val processor = MessageReplyProcessor(
                    getCurrentSession = { app.httpClient.currentSession() },
                    restoreSession = { app.httpClient.restoreSession() },
                    fetchGroups = { app.httpClient.fetchGroups() },
                    getCards = { app.cachedCards },
                    fetchCards = {
                        val session = app.httpClient.currentSession()
                        if (session == null) {
                            ApiResult.Failure(ApiError.Unauthorized("No session"))
                        } else {
                            app.sseClient.fetchCardsSnapshot(session).also { res ->
                                if (res is ApiResult.Success) {
                                    app.cachedCards = res.value
                                }
                            }
                        }
                    },
                    sendAgentMessage = { id, text ->
                        app.httpClient.sendAgentMessage(id, text, emptyList())
                    },
                    sendGroupMessage = { groupId, text, toMembers ->
                        app.httpClient.sendGroupMessage(groupId, text, emptyList(), toMembers)
                    },
                    markAgentRead = { id ->
                        app.httpClient.markAgentConversationRead(id)
                    },
                    markGroupRead = { groupId ->
                        app.httpClient.markGroupConversationRead(groupId)
                    },
                    onSent = { sentTarget, sentText ->
                        app.messageNotifications.onReplySent(sentTarget, sentText)
                    },
                    onFailed = { failedTarget, unsentText, kind, detail ->
                        val feedback = when (kind) {
                            ReplyFailureKind.SessionExpired ->
                                context.getString(R.string.notif_reply_session_expired)
                            ReplyFailureKind.AgentOffline ->
                                context.getString(R.string.notif_reply_agent_offline)
                            ReplyFailureKind.UnresolvedMention ->
                                context.getString(R.string.notif_reply_unresolved_mention)
                            ReplyFailureKind.UncertainDelivery ->
                                context.getString(R.string.notif_reply_uncertain)
                            ReplyFailureKind.Rejected -> {
                                if (detail.isNotBlank()) {
                                    context.getString(R.string.notif_reply_failed_detail, detail)
                                } else {
                                    context.getString(R.string.notif_reply_failed)
                                }
                            }
                        }
                        app.messageNotifications.onReplyFailed(
                            target = failedTarget,
                            unsentText = unsentText,
                            feedback = feedback,
                            preserveDraft = kind != ReplyFailureKind.UncertainDelivery,
                        )
                    },
                )
                processor.execute(target, replyText)
            } finally {
                app.messageNotifications.endReply(target.key)
                pending.finish()
            }
        }
    }

    companion object {
        const val KEY_REPLY_TEXT = "koine_reply_text"
        private const val EXTRA_TARGET_TYPE = "target_type"
        private const val EXTRA_TARGET_ID = "target_id"
        private const val EXTRA_GROUP_NS = "group_ns"
        private const val EXTRA_GROUP_NAME = "group_name"

        fun createIntent(context: Context, target: ChatTarget): Intent {
            return Intent(context, MessageReplyReceiver::class.java).apply {
                data = Uri.Builder()
                    .scheme("koine")
                    .authority("reply")
                    .appendPath(target.key)
                    .build()
                putExtra(EXTRA_TARGET_TYPE, target.favoriteKind)
                putExtra(EXTRA_TARGET_ID, target.favoriteId)
                if (target is ChatTarget.Group) {
                    putExtra(EXTRA_GROUP_NS, target.namespace)
                    putExtra(EXTRA_GROUP_NAME, target.name)
                }
            }
        }

        internal fun parseTarget(intent: Intent): ChatTarget? {
            val type = intent.getStringExtra(EXTRA_TARGET_TYPE) ?: return null
            val id = intent.getStringExtra(EXTRA_TARGET_ID)?.takeIf { it.isNotBlank() } ?: return null
            return when (type) {
                "agent" -> ChatTarget.Agent(id)
                "group" -> {
                    val ns = intent.getStringExtra(EXTRA_GROUP_NS)?.takeIf { it.isNotBlank() }
                        ?: id.substringBefore(':', "default")
                    val name = intent.getStringExtra(EXTRA_GROUP_NAME)?.takeIf { it.isNotBlank() }
                        ?: id.substringAfter(':', id)
                    ChatTarget.Group(groupId = id, namespace = ns, name = name)
                }
                else -> null
            }
        }
    }
}
