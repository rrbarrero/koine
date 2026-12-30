package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.data.model.GroupSendResponse
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MessageReplyProcessorTest {

    private val session = ActiveSession(
        serverUrl = "https://koine.example",
        username = "admin",
        cookie = "c",
        csrf = "x",
        expiresAt = "2026-12-30T00:00:00Z",
    )

    @Test
    fun buildPreviewLinesSelectsLatestUnreadAndTrimsLongMessages() {
        val messages = listOf(
            ChatMessage(id = "1", direction = "received", from = "default:reef", text = "Older message", at = "2026-12-29T10:00:00Z"),
            ChatMessage(id = "2", direction = "sent", from = "operator", text = "My reply", at = "2026-12-29T10:01:00Z"),
            ChatMessage(id = "3", direction = "received", from = "default:reef", text = "First unread", at = "2026-12-29T10:02:00Z"),
            ChatMessage(id = "4", direction = "received", from = "default:reef", text = "a".repeat(300), at = "2026-12-29T10:03:00Z"),
        )

        val lines = MessageNotificationContent.buildPreviewLines(
            messages = messages,
            unreadCount = 2,
            fallbackSender = "reef",
            fallbackText = null,
            fallbackAtIso = "2026-12-29T10:03:00Z",
        )
        assertEquals(2, lines.size)
        assertEquals("reef", lines[0].senderName)
        assertEquals("First unread", lines[0].text)
        assertEquals(MessageNotificationContent.MAX_TEXT_CHARS, lines[1].text.length)
        assertTrue(lines[1].text.endsWith("…"))
    }

    @Test
    fun agentReplySendsOnceMarksReadAndNotifiesSuccess() = runTest {
        var sendCount = 0
        var markedRead = false
        var sentText: String? = null

        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(emptyList()) },
            getCards = { emptyMap() },
            sendAgentMessage = { id, text ->
                sendCount++
                assertEquals("default:reef", id)
                ApiResult.Success(ChatMessage(id = "m1", direction = "sent", text = text))
            },
            sendGroupMessage = { _, _, _ -> error("unexpected") },
            markAgentRead = {
                markedRead = true
                ApiResult.Success(Unit)
            },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, text -> sentText = text },
            onFailed = { _, _, _, _ -> error("unexpected failure") },
        )

        val outcome = processor.execute(ChatTarget.Agent("default:reef"), "  On it!  ")
        assertEquals(ReplyOutcome.Sent, outcome)
        assertEquals(1, sendCount)
        assertTrue(markedRead)
        assertEquals("On it!", sentText)
    }

    @Test
    fun groupReplyUsesDefaultRecipientsAndResolvesMentions() = runTest {
        val recipients = mutableListOf<List<String>>()
        val group = GroupInfo(
            id = "default:dev",
            namespace = "default",
            name = "dev",
            members = listOf("reef", "prism"),
            mode = GroupMode(mentionsOnly = true),
        )
        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(listOf(group)) },
            getCards = { emptyMap() },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, toMembers ->
                recipients.add(toMembers)
                ApiResult.Success(GroupSendResponse(messageId = "g1"))
            },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> },
            onFailed = { _, _, _, _ -> error("unexpected") },
        )

        assertEquals(ReplyOutcome.Sent, processor.execute(ChatTarget.Group("default:dev", "default", "dev"), "Hello all"))
        assertEquals(ReplyOutcome.Sent, processor.execute(ChatTarget.Group("default:dev", "default", "dev"), "@prism please check"))
        assertEquals(emptyList<String>(), recipients[0])
        assertEquals(listOf("prism"), recipients[1])
    }

    @Test
    fun groupReplyFetchesCardsToResolveAliasMention() = runTest {
        val recipients = mutableListOf<List<String>>()
        var fetchCardsCalls = 0
        val group = GroupInfo(
            id = "default:dev",
            namespace = "default",
            name = "dev",
            members = listOf("cachyos-antigravity-koine", "mac-claude-koine"),
            mode = GroupMode(mentionsOnly = true),
        )
        val fetchedCards = mapOf(
            "default:cachyos-antigravity-koine" to AgentCard(
                id = "cachyos-antigravity-koine",
                namespace = "default",
                alias = "isle",
                online = true,
            ),
            "default:mac-claude-koine" to AgentCard(
                id = "mac-claude-koine",
                namespace = "default",
                alias = "reef",
                online = true,
            ),
        )
        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(listOf(group)) },
            getCards = { emptyMap() },
            fetchCards = {
                fetchCardsCalls++
                ApiResult.Success(fetchedCards)
            },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, toMembers ->
                recipients.add(toMembers)
                ApiResult.Success(GroupSendResponse(messageId = "g2"))
            },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> },
            onFailed = { _, _, _, _ -> error("unexpected") },
        )

        val outcome = processor.execute(
            ChatTarget.Group("default:dev", "default", "dev"),
            "@isle revisa esto",
        )
        assertEquals(ReplyOutcome.Sent, outcome)
        assertEquals(1, fetchCardsCalls)
        assertEquals(listOf(listOf("cachyos-antigravity-koine")), recipients)
    }

    @Test
    fun groupReplyWithMentionDoesNotSendWhenFetchGroupsFailsAndPreservesDraft() = runTest {
        var sendCount = 0
        var failedKind: ReplyFailureKind? = null
        var preservedText: String? = null

        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Failure(ApiError.Network("offline")) },
            getCards = { emptyMap() },
            fetchCards = { ApiResult.Success(emptyMap()) },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, _ ->
                sendCount++
                ApiResult.Success(GroupSendResponse(messageId = "g3"))
            },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> error("must not send when fetchGroups fails") },
            onFailed = { _, text, kind, _ ->
                preservedText = text
                failedKind = kind
            },
        )

        val outcome = processor.execute(
            ChatTarget.Group("default:dev", "default", "dev"),
            "@isle solo para ti",
        )
        assertTrue(outcome is ReplyOutcome.Failed && outcome.kind == ReplyFailureKind.UnresolvedMention)
        assertEquals(0, sendCount)
        assertEquals(ReplyFailureKind.UnresolvedMention, failedKind)
        assertEquals("@isle solo para ti", preservedText)
    }

    @Test
    fun groupReplyWithUnresolvedMentionDoesNotSendAndPreservesDraft() = runTest {
        var sendCount = 0
        var failedKind: ReplyFailureKind? = null
        var preservedText: String? = null
        val group = GroupInfo(
            id = "default:dev",
            namespace = "default",
            name = "dev",
            members = listOf("mac-claude-koine"),
            mode = GroupMode(mentionsOnly = true),
        )
        val fetchedCards = mapOf(
            "default:mac-claude-koine" to AgentCard(
                id = "mac-claude-koine",
                namespace = "default",
                alias = "reef",
                online = true,
            ),
        )

        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(listOf(group)) },
            getCards = { emptyMap() },
            fetchCards = { ApiResult.Success(fetchedCards) },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, _ ->
                sendCount++
                ApiResult.Success(GroupSendResponse(messageId = "g4"))
            },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> error("must not send when mention is unresolved") },
            onFailed = { _, text, kind, _ ->
                preservedText = text
                failedKind = kind
            },
        )

        val outcome = processor.execute(
            ChatTarget.Group("default:dev", "default", "dev"),
            "@nobody revisa esto",
        )
        assertTrue(outcome is ReplyOutcome.Failed && outcome.kind == ReplyFailureKind.UnresolvedMention)
        assertEquals(0, sendCount)
        assertEquals(ReplyFailureKind.UnresolvedMention, failedKind)
        assertEquals("@nobody revisa esto", preservedText)
    }

    @Test
    fun groupReplyWithEmailAddressIsNotTreatedAsUnresolvedMention() = runTest {
        val recipients = mutableListOf<List<String>>()
        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Failure(ApiError.Network("should not be called")) },
            getCards = { emptyMap() },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, toMembers ->
                recipients.add(toMembers)
                ApiResult.Success(GroupSendResponse(messageId = "g5"))
            },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> },
            onFailed = { _, _, _, _ -> error("unexpected") },
        )

        val outcome = processor.execute(
            ChatTarget.Group("default:dev", "default", "dev"),
            "Contact user@example.com for access",
        )
        assertEquals(ReplyOutcome.Sent, outcome)
        assertEquals(listOf(emptyList<String>()), recipients)
    }

    @Test
    fun networkTimeoutReportsUncertainDeliveryWithoutRetrying() = runTest {
        var attempts = 0
        var reportedKind: ReplyFailureKind? = null
        var preservedText: String? = null

        val processor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(emptyList()) },
            getCards = { emptyMap() },
            sendAgentMessage = { _, _ ->
                attempts++
                delay(500)
                ApiResult.Failure(ApiError.Network("timeout"))
            },
            sendGroupMessage = { _, _, _ -> error("unexpected") },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> error("unexpected") },
            onFailed = { _, text, kind, _ ->
                preservedText = text
                reportedKind = kind
            },
            timeoutMs = 50L,
        )

        val outcome = processor.execute(ChatTarget.Agent("default:reef"), "Important reply")
        assertTrue(outcome is ReplyOutcome.Failed && outcome.kind == ReplyFailureKind.UncertainDelivery)
        assertEquals(1, attempts)
        assertEquals(ReplyFailureKind.UncertainDelivery, reportedKind)
        assertEquals("Important reply", preservedText)
    }

    @Test
    fun offlineAgentAndExpiredSessionMapToExpectedFailureKinds() = runTest {
        var lastKind: ReplyFailureKind? = null
        val offlineProcessor = MessageReplyProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchGroups = { ApiResult.Success(emptyList()) },
            getCards = { emptyMap() },
            sendAgentMessage = { _, _ -> ApiResult.Failure(ApiError.Conflict("agent offline")) },
            sendGroupMessage = { _, _, _ -> error("unexpected") },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> },
            onFailed = { _, _, kind, _ -> lastKind = kind },
        )
        offlineProcessor.execute(ChatTarget.Agent("default:reef"), "ping")
        assertEquals(ReplyFailureKind.AgentOffline, lastKind)

        val expiredProcessor = MessageReplyProcessor(
            getCurrentSession = { null },
            restoreSession = { ApiResult.Success(null) },
            fetchGroups = { ApiResult.Success(emptyList()) },
            getCards = { emptyMap() },
            sendAgentMessage = { _, _ -> error("unexpected") },
            sendGroupMessage = { _, _, _ -> error("unexpected") },
            markAgentRead = { ApiResult.Success(Unit) },
            markGroupRead = { ApiResult.Success(Unit) },
            onSent = { _, _ -> },
            onFailed = { _, _, kind, _ -> lastKind = kind },
        )
        expiredProcessor.execute(ChatTarget.Agent("default:reef"), "ping")
        assertEquals(ReplyFailureKind.SessionExpired, lastKind)
    }
}
