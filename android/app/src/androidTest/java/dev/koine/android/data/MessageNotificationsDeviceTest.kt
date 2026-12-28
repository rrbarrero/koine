package dev.koine.android.data

import android.app.Notification
import android.app.NotificationManager
import android.service.notification.StatusBarNotification
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.MainActivity
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.push.MessageNotifications
import org.junit.Assert.*
import org.junit.Test

class MessageNotificationsDeviceTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as KoineApplication
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val notifications = app.messageNotifications

    private fun awaitMessages(count: Int, unread: Int? = null): List<StatusBarNotification> {
        val deadline = SystemClock.elapsedRealtime() + 5000
        do {
            val messages = manager.activeNotifications.filter {
                it.notification.channelId == KoineNotificationHelper.CHANNEL_MESSAGES
            }
            if (messages.size == count && (unread == null || messages.any { it.tag != null && it.notification.number == unread })) {
                return messages
            }
            SystemClock.sleep(50)
        } while (SystemClock.elapsedRealtime() < deadline)
        error("Expected $count message notifications")
    }

    @Test
    fun twoDestinationsAndIndependentDismissal() {
        val agent = ChatTarget.Agent("a:alpha")
        val group = ChatTarget.Group("b:alpha", "b", "alpha")
        val activity = ConversationsActivityResponse(
            listOf(AgentConversationSummary(agent.identity, unread = 2)),
            listOf(GroupConversationSummary(group.namespace, group.name, unread = 1)),
        )
        notifications.clear()
        try {
            val oldRequest = notifications.beginFetch()
            notifications.reconcile(notifications.beginFetch(), activity, push = true)
            val posted = awaitMessages(3)
            assertEquals(1, posted.count { it.notification.flags and Notification.FLAG_GROUP_SUMMARY != 0 })
            notifications.reconcile(oldRequest, ConversationsActivityResponse(), push = false)
            for (target in listOf(agent, group)) {
                val child = posted.single { it.tag == target.key }.notification
                assertNotNull(child.publicVersion)
                val monitor = instrumentation.addMonitor(MainActivity::class.java.name, null, false)
                child.contentIntent.send()
                val opened = monitor.waitForActivityWithTimeout(5000) ?: error("No activity")
                assertEquals(target.favoriteKind, opened.intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_TYPE))
                assertEquals(target.favoriteId, opened.intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_ID))
                instrumentation.runOnMainSync { opened.finish() }
                instrumentation.removeMonitor(monitor)
                val deadline = SystemClock.elapsedRealtime() + 5000
                while (!opened.isDestroyed && SystemClock.elapsedRealtime() < deadline) SystemClock.sleep(50)
                assertTrue(opened.isDestroyed)
            }
            notifications.showing(agent)
            assertEquals(group.key, awaitMessages(2).single { it.tag != null }.tag)
            notifications.showing(group)
            awaitMessages(0)
        } finally {
            notifications.clear()
        }
    }

    private val first = AgentConversationSummary("a:alpha", "2026-12-27T20:00:00Z", 3)
    private val second = AgentConversationSummary("b:beta", "2026-12-27T20:01:00Z", 1)
    private val later = first.copy(lastAt = "2026-12-27T20:02:00Z", unread = 1)

    private fun push(coordinator: MessageNotifications, vararg chats: AgentConversationSummary) {
        coordinator.reconcile(coordinator.beginFetch(), ConversationsActivityResponse(chats.toList()), true)
    }

    private fun dismiss() {
        for (item in awaitMessages(2)) manager.cancel(item.tag, item.id)
        awaitMessages(0)
    }

    private fun verifyDismissal(restart: Boolean) {
        notifications.clear()
        try {
            push(notifications, first)
            dismiss()
            val coordinator = if (restart) MessageNotifications(app) else notifications
            push(coordinator, first, second)
            assertEquals("agent:b:beta", awaitMessages(2).single { it.tag != null }.tag)
        } finally {
            notifications.clear()
        }
    }

    @Test fun dismissedChatStaysDismissed() = verifyDismissal(false)
    @Test fun dismissedChatStaysDismissedAfterRestart() = verifyDismissal(true)

    @Test
    fun newMessageAfterDismissalAlertsAgain() {
        notifications.clear()
        try {
            push(notifications, first)
            dismiss()
            push(notifications, later)
            val item = awaitMessages(2, unread = 1).single { it.tag != null }.notification
            assertEquals(1, item.number)
            assertEquals(0, item.flags and Notification.FLAG_ONLY_ALERT_ONCE)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun newerMessageWithLowerCountAlerts() {
        notifications.clear()
        try {
            push(notifications, first)
            awaitMessages(2)
            push(notifications, later)
            val item = awaitMessages(2, unread = 1).single { it.tag != null }.notification
            assertEquals(1, item.number)
            assertEquals(0, item.flags and Notification.FLAG_ONLY_ALERT_ONCE)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun latePushUsesLatestRefreshOnlyOnce() {
        notifications.clear()
        try {
            val oldPush = notifications.beginFetch()
            val failedPush = notifications.beginFetch()
            val latest = ConversationsActivityResponse(listOf(second))
            notifications.reconcile(notifications.beginFetch(), latest, false)
            awaitMessages(0)
            notifications.reconcile(oldPush, ConversationsActivityResponse(), true)
            assertEquals("agent:b:beta", awaitMessages(2).single { it.tag != null }.tag)
            dismiss()
            notifications.showGeneric(failedPush)
            awaitMessages(0)
            val anotherFailure = notifications.beginFetch()
            notifications.reconcile(notifications.beginFetch(), ConversationsActivityResponse(listOf(first)), false)
            notifications.showGeneric(anotherFailure)
            assertEquals("agent:a:alpha", awaitMessages(2).single { it.tag != null }.tag)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun latePushCannotCrossLogout() {
        notifications.clear()
        val old = notifications.beginFetch()
        notifications.reconcile(notifications.beginFetch(), ConversationsActivityResponse(listOf(first)), false)
        notifications.clear()
        notifications.reconcile(old, ConversationsActivityResponse(listOf(first)), true)
        notifications.showGeneric(old)
        awaitMessages(0)
        notifications.reconcile(notifications.beginFetch(), ConversationsActivityResponse(listOf(first)), false)
        notifications.reconcile(old, ConversationsActivityResponse(listOf(second)), true)
        notifications.showGeneric(old)
        awaitMessages(0)
        push(notifications, first)
        try {
            awaitMessages(2)
        } finally {
            notifications.clear()
        }
    }
}
