package dev.koine.android.data.push

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.app.NotificationCompat
import dev.koine.android.MainActivity
import dev.koine.android.R
import dev.koine.android.data.chats.ChatSyncLogic
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.push.KoineNotificationHelper.CHANNEL_MESSAGES

internal data class UnreadChat(val target: ChatTarget, val count: Int, val lastAt: String)

internal data class NotificationChanges(
    val cancel: Set<String>,
    val post: List<UnreadChat>,
    val unread: Set<String>,
    val summary: Boolean,
)

internal fun reconcileMessages(
    activity: ConversationsActivityResponse,
    active: Map<String, Pair<Int, String>>,
    visible: String?,
    push: Boolean,
): NotificationChanges {
    val unread = buildList {
        for (agent in activity.agents) {
            if (agent.unread > 0) add(UnreadChat(ChatTarget.Agent(agent.peer), agent.unread, agent.lastAt))
        }
        for (group in activity.groups) {
            if (group.unread > 0) {
                val target = ChatTarget.Group(group.groupId, group.namespace, group.name)
                add(UnreadChat(target, group.unread, group.lastAt))
            }
        }
    }.associateBy { it.target.key } - visible.orEmpty()
    val cancel = active.keys - unread.keys
    val post = unread.values.filter { chat ->
        val previous = active[chat.target.key]
        if (previous == null) return@filter push
        val newer = ChatSyncLogic.isStrictlyNewer(chat.lastAt, previous.second)
        if (push) chat.count > previous.first || (chat.count == previous.first && newer)
        else chat.count < previous.first
    }
    return NotificationChanges(cancel, post, unread.keys, active.keys.any { it !in cancel } || post.isNotEmpty())
}

/** One coordinator per process. A slower UI fetch must not undo a later push, or vice versa. */
internal class MessageNotifications(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private var issued = 0L
    private var applied = 0L
    private var visible: String? = null
    private var unreadKeys = emptySet<String>()
    private val openedAt = mutableMapOf<String, Long>()

    @Synchronized
    fun beginFetch(): Long = ++issued

    fun clearLegacy() = manager.cancel(42001)

    private fun activeChats() = manager.activeNotifications.filter { it.id == CHAT_ID && it.tag != null }
        .associate { it.tag!! to (it.notification.number to it.notification.extras.getString(LAST_AT).orEmpty()) }

    @Synchronized
    fun showing(target: ChatTarget?) {
        visible = target?.key
        if (target != null) {
            openedAt[target.key] = issued
            val remaining = activeChats().keys - target.key
            manager.cancel(target.key, CHAT_ID)
            if (remaining.isEmpty()) manager.cancel(SUMMARY_ID)
        }
    }

    @Synchronized
    fun read(target: ChatTarget) {
        unreadKeys = unreadKeys - target.key
        if (unreadKeys.isEmpty() && activeChats().isEmpty()) manager.cancel(GENERIC_ID)
    }

    @Synchronized
    fun clear() {
        applied = ++issued
        visible = null
        unreadKeys = emptySet()
        openedAt.clear()
        for (key in activeChats().keys) manager.cancel(key, CHAT_ID)
        manager.cancel(SUMMARY_ID)
        manager.cancel(GENERIC_ID)
        clearLegacy()
    }

    @Synchronized
    fun showGeneric(request: Long) {
        if (request <= applied) return
        KoineNotificationHelper.showGenericNotification(context, CHANNEL_MESSAGES, null, GENERIC_ID)
    }

    @Synchronized
    fun reconcile(request: Long, activity: ConversationsActivityResponse, push: Boolean) {
        if (request <= applied) return
        applied = request
        val filtered = activity.copy(
            agents = activity.agents.filter { (openedAt["agent:${it.peer}"] ?: 0L) < request },
            groups = activity.groups.filter { (openedAt["group:${it.groupId}"] ?: 0L) < request },
        )
        openedAt.entries.removeAll { it.value < request }
        val changes = reconcileMessages(filtered, activeChats(), visible, push)
        unreadKeys = changes.unread
        for (key in changes.cancel) manager.cancel(key, CHAT_ID)
        if (changes.unread.isEmpty()) manager.cancel(GENERIC_ID)
        if (!changes.summary) manager.cancel(SUMMARY_ID)
        if (changes.post.isEmpty() || !KoineNotificationHelper.hasNotificationPermission(context)) return
        for (chat in changes.post) {
            val name = when (val target = chat.target) {
                is ChatTarget.Agent -> target.identity.substringAfter(':')
                is ChatTarget.Group -> target.name
            }
            val body = if (chat.count == 1) context.getString(R.string.notif_message_unread_one)
                else context.getString(R.string.notif_message_unread_other, chat.count)
            val notification = builder(chat.target)
                .setContentTitle(name)
                .setContentText(body)
                .setOnlyAlertOnce(!push)
                .setNumber(chat.count)
                .apply { extras.putString(LAST_AT, chat.lastAt) }
                .build()
            manager.notify(chat.target.key, CHAT_ID, notification)
        }
        manager.notify(SUMMARY_ID, builder(null)
            .setGroupSummary(true)
            .setContentTitle(context.getString(R.string.notif_message_title))
            .setContentText(context.getString(R.string.notif_public_message_body))
            .setOnlyAlertOnce(true)
            .build())
    }

    private fun builder(target: ChatTarget?): NotificationCompat.Builder {
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
            putExtra(KoineNotificationHelper.EXTRA_OPEN_TAB, "chats")
            if (target != null) {
                data = Uri.Builder().scheme("koine").authority("chat").appendPath(target.key).build()
                putExtra(KoineNotificationHelper.EXTRA_CHAT_TYPE, target.favoriteKind)
                putExtra(KoineNotificationHelper.EXTRA_CHAT_ID, target.favoriteId)
                if (target is ChatTarget.Group) {
                    putExtra(KoineNotificationHelper.EXTRA_CHAT_NS, target.namespace)
                    putExtra(KoineNotificationHelper.EXTRA_CHAT_NAME, target.name)
                }
            }
        }
        val open = PendingIntent.getActivity(context, CHAT_ID, intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val public = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(context.getString(R.string.notif_public_message_body))
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .build()
        return NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setContentIntent(open)
            .setGroup("koine.messages")
            .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
            .setAutoCancel(true)
    }

    companion object {
        const val GENERIC_ID = 42002
        private const val CHAT_ID = 42003
        private const val SUMMARY_ID = 42004
        private const val LAST_AT = "koine.lastAt"
    }
}
