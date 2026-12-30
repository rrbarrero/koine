package dev.koine.android.ui

import android.app.Notification
import android.app.NotificationManager
import android.os.Build
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationCompat
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.KoineApplication
import dev.koine.android.MainActivity
import dev.koine.android.R
import dev.koine.android.data.launch.SessionOpenStatus
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.push.MessageReplyReceiver
import dev.koine.android.data.push.NotificationMessageLine
import dev.koine.android.ui.agents.SessionsScreen
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.ChatsListScreen
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import java.time.Instant

/**
 * Device-level verification for Android 0.6.0 on API 29+ emulators:
 * - Two simultaneous chats (agent + group) with MessagingStyle previews,
 *   generic lockscreen publicVersion, and distinct mutable RemoteInput actions.
 * - Inline reply feedback (sent, offline/rejected with draft preservation,
 *   uncertain delivery without draft preservation).
 * - Incoming message while a reply is in flight does not clobber the active reply.
 * - Double-tap on "Open session" only submits once.
 */
class Android060DeviceVerificationTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as KoineApplication
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val notifications = app.messageNotifications

    private fun awaitMessageNotifications(expectedCount: Int): List<android.service.notification.StatusBarNotification> {
        val deadline = SystemClock.elapsedRealtime() + 5_000L
        do {
            val active = manager.activeNotifications.filter {
                it.notification.channelId == KoineNotificationHelper.CHANNEL_MESSAGES
            }
            if (active.size == expectedCount) return active
            SystemClock.sleep(50)
        } while (SystemClock.elapsedRealtime() < deadline)
        val actual = manager.activeNotifications.filter {
            it.notification.channelId == KoineNotificationHelper.CHANNEL_MESSAGES
        }
        error("Expected $expectedCount message notifications, found ${actual.size}: ${actual.map { it.tag }}")
    }

    @Test
    fun twoChatsMessagingStyleLockscreenAndDistinctRemoteInputs() {
        val agent = ChatTarget.Agent("default:alpha")
        val group = ChatTarget.Group("default:team", "default", "team")
        val now = Instant.now()
        val activity = ConversationsActivityResponse(
            agents = listOf(
                AgentConversationSummary(
                    peer = agent.identity,
                    lastAt = now.toString(),
                    unread = 2,
                    lastText = "Secret agent preview",
                    lastFrom = "default:alpha",
                ),
            ),
            groups = listOf(
                GroupConversationSummary(
                    namespace = group.namespace,
                    name = group.name,
                    lastAt = now.toString(),
                    unread = 1,
                    lastText = "Secret group preview",
                    lastFrom = "default:beta",
                ),
            ),
        )
        val previews = mapOf(
            agent.key to listOf(
                NotificationMessageLine("alpha", "First secret line", now.minusSeconds(10).toEpochMilli()),
                NotificationMessageLine("alpha", "Secret agent preview", now.toEpochMilli()),
            ),
            group.key to listOf(
                NotificationMessageLine("beta", "Secret group preview", now.toEpochMilli()),
            ),
        )

        notifications.clear()
        try {
            notifications.reconcile(notifications.beginFetch(), activity, push = true, previews = previews)
            val posted = awaitMessageNotifications(3) // 2 chats + 1 summary

            val agentNotif = posted.single { it.tag == agent.key }.notification
            val groupNotif = posted.single { it.tag == group.key }.notification

            // Both notifications must have generic publicVersion with NO message text
            for (notif in listOf(agentNotif, groupNotif)) {
                val pub = notif.publicVersion
                assertNotNull("Expected generic publicVersion for lockscreen", pub)
                val pubText = pub.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
                assertFalse("Lockscreen publicVersion must not leak preview text", pubText.contains("Secret"))
                assertEquals(Notification.VISIBILITY_PRIVATE, notif.visibility)
            }

            // MessagingStyle must be attached
            assertNotNull(NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(agentNotif))
            assertNotNull(NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(groupNotif))

            // Both have RemoteInput reply actions with distinct PendingIntents and auth required on API 31+
            val agentAction = requireNotNull(NotificationCompat.getAction(agentNotif, 0))
            val groupAction = requireNotNull(NotificationCompat.getAction(groupNotif, 0))
            assertEquals(MessageReplyReceiver.KEY_REPLY_TEXT, agentAction.remoteInputs?.firstOrNull()?.resultKey)
            assertEquals(MessageReplyReceiver.KEY_REPLY_TEXT, groupAction.remoteInputs?.firstOrNull()?.resultKey)
            assertNotEquals(agentAction.actionIntent, groupAction.actionIntent)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                assertTrue("Reply action must require device unlock on API 31+", agentAction.isAuthenticationRequired)
                assertTrue("Reply action must require device unlock on API 31+", groupAction.isAuthenticationRequired)
            }

            // Replying to agent updates agent notification with reply and keeps group untouched
            notifications.onReplySent(agent, "On it now")
            val replyDeadline = SystemClock.elapsedRealtime() + 5_000L
            var hasSentReply = false
            var afterReply = awaitMessageNotifications(3)
            while (SystemClock.elapsedRealtime() < replyDeadline) {
                afterReply = awaitMessageNotifications(3)
                val updatedAgent = afterReply.single { it.tag == agent.key }.notification
                val updatedStyle = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(updatedAgent)
                if (updatedStyle?.messages?.any { it.text.toString().contains("On it now") } == true) {
                    hasSentReply = true
                    break
                }
                SystemClock.sleep(50)
            }
            assertTrue("Expected sent reply in MessagingStyle", hasSentReply)
            // Group notification still present with 1 unread
            val stillGroup = afterReply.single { it.tag == group.key }.notification
            assertEquals(1, stillGroup.number)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun replyFailurePreservesDraftAndUncertainDoesNot() {
        val agent = ChatTarget.Agent("default:offline-agent")
        notifications.clear()
        try {
            // 1. Confirmed rejection / offline -> preserves draft in RemoteInputHistory and open intent
            notifications.onReplyFailed(
                target = agent,
                unsentText = "Draft kept on failure",
                feedback = app.getString(R.string.notif_reply_agent_offline),
                preserveDraft = true,
            )
            val rejectedNotif = awaitMessageNotifications(1).single { it.tag == agent.key }.notification
            val history = rejectedNotif.extras.getCharSequenceArray(Notification.EXTRA_REMOTE_INPUT_HISTORY)
            assertEquals("Draft kept on failure", history?.firstOrNull()?.toString())
            assertEquals(1, NotificationCompat.getActionCount(rejectedNotif))

            val monitor = instrumentation.addMonitor(MainActivity::class.java.name, null, false)
            rejectedNotif.contentIntent.send()
            val opened = monitor.waitForActivityWithTimeout(5_000L) ?: error("MainActivity did not open")
            assertEquals(
                "Draft kept on failure",
                opened.intent.getStringExtra(KoineNotificationHelper.EXTRA_DRAFT_TEXT),
            )
            instrumentation.runOnMainSync { opened.finish() }
            instrumentation.removeMonitor(monitor)

            // 2. Uncertain delivery (network drop / timeout) -> warns without reply action or auto-retry draft
            notifications.onReplyFailed(
                target = agent,
                unsentText = "Uncertain message",
                feedback = app.getString(R.string.notif_reply_uncertain),
                preserveDraft = false,
            )
            SystemClock.sleep(150)
            val uncertainNotif = awaitMessageNotifications(1).single { it.tag == agent.key }.notification
            assertEquals(0, NotificationCompat.getActionCount(uncertainNotif))
            val uncertainMonitor = instrumentation.addMonitor(MainActivity::class.java.name, null, false)
            uncertainNotif.contentIntent.send()
            val opened2 = uncertainMonitor.waitForActivityWithTimeout(5_000L) ?: error("MainActivity did not open")
            assertNull(opened2.intent.getStringExtra(KoineNotificationHelper.EXTRA_DRAFT_TEXT))
            instrumentation.runOnMainSync { opened2.finish() }
            instrumentation.removeMonitor(uncertainMonitor)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun incomingMessageDuringReplyDoesNotClobberInFlightReply() {
        val agent = ChatTarget.Agent("default:busy-agent")
        val t1 = Instant.now()
        val t2 = t1.plusSeconds(5)
        notifications.clear()
        try {
            val first = ConversationsActivityResponse(
                agents = listOf(AgentConversationSummary(agent.identity, t1.toString(), unread = 1, lastText = "First")),
            )
            notifications.reconcile(notifications.beginFetch(), first, push = true)
            awaitMessageNotifications(2) // child + summary

            // Simulate reply in progress; another message arrives while replying
            notifications.beginReply(agent.key)
            val second = ConversationsActivityResponse(
                agents = listOf(AgentConversationSummary(agent.identity, t2.toString(), unread = 2, lastText = "Second")),
            )
            notifications.reconcile(notifications.beginFetch(), second, push = true)
            SystemClock.sleep(150)

            // Notification was NOT clobbered while replying (still unread=1 from before beginReply)
            val child = awaitMessageNotifications(2).single { it.tag == agent.key }.notification
            assertEquals(1, child.number)
            notifications.endReply(agent.key)
        } finally {
            notifications.clear()
        }
    }

    @Test
    fun doubleTapOpenSessionSubmitsOnlyOnce() {
        val launcher = LauncherInfo(
            id = "default:test-launcher",
            host = "workstation",
            clients = listOf("claude"),
            projects = listOf("/workspace/koine"),
        )
        var submitCount = 0
        val openLabel = instrumentation.targetContext.getString(R.string.sessions_open_button)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                var isSubmitting by remember { mutableStateOf(false) }
                var status by remember { mutableStateOf<SessionOpenStatus?>(null) }
                SessionsScreen(
                    launchers = listOf(launcher),
                    hostLabels = mapOf("workstation" to "Workstation"),
                    isLoading = false,
                    isSubmitting = isSubmitting,
                    errorMessage = null,
                    openStatus = status,
                    onBack = {},
                    onRefresh = {},
                    onStartSession = { _, _, _, _ ->
                        submitCount++
                        isSubmitting = true
                        status = SessionOpenStatus.Opening
                    },
                    onOpenChat = {},
                    onDismissStatus = {},
                )
            }
        }

        composeRule.onNodeWithText(openLabel).assertIsDisplayed()
        // Rapid double tap
        composeRule.onNodeWithText(openLabel).performClick()
        composeRule.onNodeWithText(openLabel).performClick()
        composeRule.waitForIdle()

        assertEquals("Double-tap must only open a single session", 1, submitCount)
    }

    @Test
    fun chatHeaderShowsClientIconWithoutJumpAndPreservesIconOnLongTitle() {
        val target = ChatTarget.Agent("default:alpha")
        var cardsState by mutableStateOf<Map<String, AgentCard>>(emptyMap())
        var titleState by mutableStateOf("alpha")

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = titleState,
                    subtitle = "Online · Workstation",
                    isOnline = true,
                    group = null,
                    cards = cardsState,
                    messages = emptyList(),
                    failedMessages = emptyList(),
                    attachmentsEnabled = false,
                    draftText = "",
                    pendingAttachments = emptyList(),
                    isLoading = false,
                    isSending = false,
                    errorMessage = null,
                    onBack = {},
                    onRefresh = {},
                    onDraftChange = {},
                    onPickAttachment = {},
                    onRemoveAttachment = {},
                    onSend = {},
                    onRetryFailed = {},
                    onDiscardFailed = {},
                    onDownloadAttachment = {},
                )
            }
        }

        val beforeBounds = composeRule.onNodeWithText("alpha").getUnclippedBoundsInRoot()
        composeRule.onNodeWithContentDescription("Claude Code").assertDoesNotExist()

        // Agent card arrives: icon appears without shifting the title
        cardsState = mapOf(
            "default:alpha" to AgentCard(
                id = "alpha",
                namespace = "default",
                kind = "claude",
                host = "workstation",
                alias = "alpha",
                online = true,
            ),
        )
        composeRule.waitForIdle()

        val afterBounds = composeRule.onNodeWithText("alpha").getUnclippedBoundsInRoot()
        composeRule.onNodeWithContentDescription("Claude Code").assertIsDisplayed()
        assertEquals("Title left should not jump", beforeBounds.left.value, afterBounds.left.value, 0.5f)
        assertEquals("Title top should not jump", beforeBounds.top.value, afterBounds.top.value, 0.5f)
        assertEquals("Title bottom should not jump", beforeBounds.bottom.value, afterBounds.bottom.value, 0.5f)

        // Very long title truncates without clipping the client icon
        val longName = "very-long-agent-name-that-must-truncate-without-clipping-the-client-icon"
        titleState = longName
        composeRule.waitForIdle()

        val iconBounds = composeRule.onNodeWithContentDescription("Claude Code")
            .assertIsDisplayed()
            .getUnclippedBoundsInRoot()
        assertTrue(
            "Client icon must keep full width on long titles (was ${iconBounds.right - iconBounds.left})",
            (iconBounds.right - iconBounds.left) >= 16.dp,
        )
    }

    @Test
    fun groupChatHeaderDoesNotShowClientIcon() {
        val group = GroupInfo(
            id = "default:team",
            namespace = "default",
            name = "team",
            alias = "Team",
            members = listOf("alpha"),
        )
        val cards = mapOf(
            "default:alpha" to AgentCard(
                id = "alpha",
                namespace = "default",
                kind = "claude",
                host = "workstation",
                alias = "alpha",
                online = true,
            ),
        )

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = ChatTarget.Group("default:team", "default", "team"),
                    title = "Team",
                    subtitle = "1/1 online",
                    isOnline = true,
                    group = group,
                    cards = cards,
                    messages = emptyList(),
                    failedMessages = emptyList(),
                    attachmentsEnabled = false,
                    draftText = "",
                    pendingAttachments = emptyList(),
                    isLoading = false,
                    isSending = false,
                    errorMessage = null,
                    onBack = {},
                    onRefresh = {},
                    onDraftChange = {},
                    onPickAttachment = {},
                    onRemoveAttachment = {},
                    onSend = {},
                    onRetryFailed = {},
                    onDiscardFailed = {},
                    onDownloadAttachment = {},
                )
            }
        }

        composeRule.onNodeWithText("Team").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Claude Code").assertDoesNotExist()
    }

    @Test
    fun sessionsScreenShowsDisconnectedLauncherAndRateLimitError() {
        var launchers by mutableStateOf(
            listOf(
                LauncherInfo(
                    id = "default:test-launcher",
                    host = "workstation",
                    clients = listOf("claude"),
                    projects = listOf("/workspace/koine"),
                ),
            ),
        )
        var status by mutableStateOf<SessionOpenStatus?>(
            SessionOpenStatus.LauncherError("Too many requests (429)"),
        )

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                SessionsScreen(
                    launchers = launchers,
                    hostLabels = mapOf("workstation" to "Workstation"),
                    isLoading = false,
                    isSubmitting = false,
                    errorMessage = null,
                    openStatus = status,
                    onBack = {},
                    onRefresh = {},
                    onStartSession = { _, _, _, _ -> },
                    onOpenChat = {},
                    onDismissStatus = { status = null },
                )
            }
        }

        composeRule.onNodeWithText("Too many requests (429)", substring = true).assertIsDisplayed()

        // Launcher disconnects mid-open
        status = SessionOpenStatus.LauncherDisconnected
        composeRule.waitForIdle()
        val disconnectedText = instrumentation.targetContext.getString(R.string.sessions_status_launcher_disconnected)
        composeRule.onNodeWithText(disconnectedText).assertIsDisplayed()

        // Launcher disappears from list
        launchers = emptyList()
        status = null
        composeRule.waitForIdle()
        val emptyTitle = instrumentation.targetContext.getString(R.string.sessions_no_launchers_title)
        composeRule.onNodeWithText(emptyTitle).assertIsDisplayed()
    }

    @Test
    fun chatsOfflineVisibilityKeepsExceptionsAndSearchFindsAll() {
        val now = Instant.now()
        val cards = mapOf(
            "default:online-a" to AgentCard(id = "online-a", namespace = "default", kind = "claude", host = "ws", alias = "reef", online = true),
            "default:offline-unread" to AgentCard(id = "offline-unread", namespace = "default", kind = "codex", host = "ws", alias = "prism", online = false),
            "default:offline-approval" to AgentCard(id = "offline-approval", namespace = "default", kind = "antigravity", host = "ws", alias = "flint", online = false),
            "default:offline-fav" to AgentCard(id = "offline-fav", namespace = "default", kind = "opencode", host = "ws", alias = "opal", online = false),
            "default:offline-plain" to AgentCard(id = "offline-plain", namespace = "default", kind = "claude", host = "ws", alias = "lamp", online = false),
        )
        val group = GroupInfo(
            id = "default:team",
            namespace = "default",
            name = "team",
            alias = "Koine Dev",
            members = listOf("offline-plain"),
        )
        val summaries = listOf(
            AgentConversationSummary("default:online-a", now.minusSeconds(10).toString(), unread = 0, lastText = "Online"),
            AgentConversationSummary("default:offline-unread", now.minusSeconds(20).toString(), unread = 1, lastText = "Unread"),
            AgentConversationSummary("default:offline-approval", now.minusSeconds(30).toString(), unread = 0, lastText = "Approval"),
            AgentConversationSummary("default:offline-fav", now.minusSeconds(40).toString(), unread = 0, lastText = "Favorite"),
            AgentConversationSummary("default:offline-plain", now.minusSeconds(50).toString(), unread = 0, lastText = "Hidden"),
        )
        val groupSummaries = listOf(
            GroupConversationSummary("default", "team", now.minusSeconds(15).toString(), unread = 0, lastText = "Group msg"),
        )
        val approvals = listOf(
            ApprovalItem(
                id = "appr-1",
                agent = "default:offline-approval",
                tool = "Bash",
                summary = "git status",
                expiresAt = now.plusSeconds(120).toString(),
            ),
        )
        val searchPlaceholder = instrumentation.targetContext.getString(R.string.chats_search_placeholder)

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = groupSummaries,
                    groups = listOf(group),
                    cards = cards,
                    hostLabels = mapOf("ws" to "Workstation"),
                    approvals = approvals,
                    favorites = setOf(ChatTarget.Agent("default:offline-fav").key),
                    favoritesSupported = true,
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    showOfflineAgents = false,
                    nowMsOverride = now.toEpochMilli(),
                )
            }
        }

        composeRule.onNodeWithText("reef").assertIsDisplayed()
        composeRule.onNodeWithText("prism").assertIsDisplayed()
        composeRule.onNodeWithText("flint").assertIsDisplayed()
        composeRule.onNodeWithText("opal").assertIsDisplayed()
        composeRule.onNodeWithText("Koine Dev").assertIsDisplayed()
        composeRule.onNodeWithText("lamp").assertDoesNotExist()

        // Searching finds even offline hidden agents
        composeRule.onNodeWithText(searchPlaceholder).performTextInput("lamp")
        composeRule.waitForIdle()
        composeRule.onNode(hasText("lamp") and !hasSetTextAction()).assertIsDisplayed()
    }
}
