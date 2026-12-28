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
    val alert: Set<String>,
    val counts: Map<String, Pair<Int, String>>,
    val summary: Boolean,
)

internal fun reconcileMessages(
    activity: ConversationsActivityResponse,
    active: Map<String, Int>,
    visible: String?,
    push: Boolean,
    notified: Map<String, Pair<Int, String>>,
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
    val alert = if (push) unread.values.filter { chat ->
        val previous = notified[chat.target.key]
        previous == null || chat.count > previous.first ||
            ChatSyncLogic.isStrictlyNewer(chat.lastAt, previous.second)
    }.mapTo(mutableSetOf()) { it.target.key } else emptySet()
    val post = unread.values.filter { chat ->
        val key = chat.target.key
        key in alert || active[key]?.let { chat.count < it } == true
    }
    return NotificationChanges(
        cancel, post, alert, unread.mapValues { it.value.count to it.value.lastAt },
        active.keys.any { it !in cancel } || post.isNotEmpty(),
    )
}

private fun ConversationsActivityResponse.withoutChat(key: String) = copy(
    agents = agents.filterNot { "agent:${it.peer}" == key },
    groups = groups.filterNot { "group:${it.groupId}" == key },
)

private fun ConversationsActivityResponse.hasUnread() = agents.any { it.unread > 0 } || groups.any { it.unread > 0 }

/** One coordinator per process. A slower UI fetch must not undo a later push, or vice versa. */
internal class MessageNotifications(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private var issued = 0L
    private var applied = 0L
    private var visible: String? = null
    private var cleared = 0L
    private var latest: ConversationsActivityResponse? = null
    private val openedAt = mutableMapOf<String, Long>()
    private val history = context.getSharedPreferences("koine_message_alerts", Context.MODE_PRIVATE)

    // Only the last alerted count and timestamp survive a dismissal or process restart.
    private fun notified() = history.all.mapNotNull { (key, value) ->
        val stamp = value as? String ?: return@mapNotNull null
        val count = stamp.substringBefore('|').toIntOrNull() ?: return@mapNotNull null
        key to (count to stamp.substringAfter('|'))
    }.toMap()

    @Synchronized
    fun beginFetch(): Long = ++issued

    fun clearLegacy() = manager.cancel(42001)

    private fun activeChats() = manager.activeNotifications.filter { it.id == CHAT_ID && it.tag != null }
        .associate { it.tag!! to it.notification.number }

    @Synchronized
    fun showing(target: ChatTarget?) {
        visible = target?.key
        if (target != null) {
            openedAt[target.key] = issued
            latest = latest?.withoutChat(target.key)
            val remaining = activeChats().keys - target.key
            manager.cancel(target.key, CHAT_ID)
            if (remaining.isEmpty()) manager.cancel(SUMMARY_ID)
        }
    }

    @Synchronized
    fun read(target: ChatTarget) {
        openedAt[target.key] = issued
        history.edit().remove(target.key).apply()
        latest = latest?.withoutChat(target.key)
        if (latest?.hasUnread() != true && activeChats().isEmpty()) manager.cancel(GENERIC_ID)
    }

    @Synchronized
    fun clear() {
        applied = ++issued
        cleared = applied
        visible = null
        latest = null
        history.edit().clear().apply()
        openedAt.clear()
        for (key in activeChats().keys) manager.cancel(key, CHAT_ID)
        manager.cancel(SUMMARY_ID)
        manager.cancel(GENERIC_ID)
        clearLegacy()
    }

    @Synchronized
    fun showGeneric(request: Long) {
        if (request <= cleared) return
        if (request <= applied) {
            latest?.let { applyActivity(it, push = true) }
            return
        }
        KoineNotificationHelper.showGenericNotification(context, CHANNEL_MESSAGES, null, GENERIC_ID)
    }

    @Synchronized
    fun reconcile(request: Long, activity: ConversationsActivityResponse, push: Boolean) {
        if (request <= cleared) return
        if (request <= applied) {
            if (push) latest?.let { applyActivity(it, push = true) }
            return
        }
        applied = request
        val filtered = activity.copy(
            agents = activity.agents.filter { (openedAt["agent:${it.peer}"] ?: 0L) < request },
            groups = activity.groups.filter { (openedAt["group:${it.groupId}"] ?: 0L) < request },
        )
        openedAt.entries.removeAll { it.value < request }
        latest = filtered
        applyActivity(filtered, push)
    }

    private fun applyActivity(activity: ConversationsActivityResponse, push: Boolean) {
        val notified = notified()
        val changes = reconcileMessages(activity, activeChats(), visible, push, notified)
        val edits = history.edit()
        for (key in notified.keys - changes.counts.keys) {
            if (key != visible) edits.remove(key)
        }
        for ((key, stamp) in changes.counts) {
            val previous = notified[key] ?: continue
            if (stamp.first < previous.first && !ChatSyncLogic.isStrictlyNewer(stamp.second, previous.second)) {
                edits.putString(key, "${stamp.first}|${previous.second}")
            }
        }
        for (key in changes.cancel) manager.cancel(key, CHAT_ID)
        if (changes.counts.isEmpty()) manager.cancel(GENERIC_ID)
        if (!changes.summary) manager.cancel(SUMMARY_ID)
        if (changes.post.isEmpty() || !KoineNotificationHelper.hasNotificationPermission(context)) {
            edits.apply()
            return
        }
        for (chat in changes.post) {
            val name = when (val target = chat.target) {
                is ChatTarget.Agent -> target.identity.substringAfter(':')
                is ChatTarget.Group -> target.name
            }
            val body = if (chat.count == 1) context.getString(R.string.notif_message_unread_one)
                else context.getString(R.string.notif_message_unread_other, chat.count)
            val alert = chat.target.key in changes.alert
            val notification = builder(chat.target)
                .setContentTitle(name)
                .setContentText(body)
                .setOnlyAlertOnce(!alert)
                .setNumber(chat.count)
                .build()
            manager.notify(chat.target.key, CHAT_ID, notification)
            if (alert) edits.putString(chat.target.key, "${chat.count}|${chat.lastAt}")
        }
        edits.apply()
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
    }
}
