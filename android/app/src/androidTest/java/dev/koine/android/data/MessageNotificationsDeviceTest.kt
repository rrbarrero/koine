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
import org.junit.Assert.*
import org.junit.Test

class MessageNotificationsDeviceTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as KoineApplication
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val notifications = app.messageNotifications

    private fun awaitMessages(count: Int): List<StatusBarNotification> {
        val deadline = SystemClock.elapsedRealtime() + 5000
        do {
            val messages = manager.activeNotifications.filter {
                it.notification.channelId == KoineNotificationHelper.CHANNEL_MESSAGES
            }
            if (messages.size == count) return messages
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
}
