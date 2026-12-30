package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.UnansweredListResponse
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.model.WaitingListResponse
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PushNotificationProcessorTest {

    private val session = ActiveSession(
        serverUrl = "https://bus.example.com",
        username = "admin",
        cookie = "cookie-1",
        csrf = "csrf-1",
        expiresAt = "2026-12-28T00:00:00Z",
    )

    private val sampleApproval = ApprovalItem(
        id = "ap-42",
        agent = "default:agent-1",
        tool = "run_command",
        summary = "cargo test",
        cwd = "/workspace/koine",
        expiresAt = "2026-12-28T00:00:00Z",
    )

    @Test
    fun approvalFetchUnauthorizedShowsGenericNotification() = runBlocking {
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val shownApprovals = mutableListOf<ApprovalItem>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Failure(ApiError.Unauthorized("expired")) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            onCancelApproval = {},
            onShowApproval = { shownApprovals += it },
            onConversations = {},
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Approval("ap-42"))

        assertTrue(shownApprovals.isEmpty())
        assertEquals(1, generics.size)
        assertEquals(KoineNotificationHelper.CHANNEL_APPROVALS, generics[0].first)
        assertEquals("approval:ap-42", generics[0].second)
    }

    @Test
    fun approvalFetchNetworkFailureShowsGenericNotification() = runBlocking {
        val generics = mutableListOf<String>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Failure(ApiError.Network("offline")) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowGeneric = { ch, _, _ -> generics += ch },
        )

        processor.handleEvent(KoinePushEvent.Approval("ap-42"))

        assertEquals(listOf(KoineNotificationHelper.CHANNEL_APPROVALS), generics)
    }

    @Test
    fun approvalFetchTimeoutShowsGenericNotification() = runBlocking {
        val generics = mutableListOf<String>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = {
                delay(500)
                ApiResult.Success(listOf(sampleApproval))
            },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowGeneric = { ch, _, _ -> generics += ch },
            timeoutMs = 50L,
        )

        processor.handleEvent(KoinePushEvent.Approval("ap-42"))

        assertEquals(listOf(KoineNotificationHelper.CHANNEL_APPROVALS), generics)
    }

    @Test
    fun approvalFetchSuccessWhenNoLongerPendingStaysSilent() = runBlocking {
        val generics = mutableListOf<String>()
        val shownApprovals = mutableListOf<ApprovalItem>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            onCancelApproval = {},
            onShowApproval = { shownApprovals += it },
            onConversations = {},
            onShowGeneric = { ch, _, _ -> generics += ch },
        )

        processor.handleEvent(KoinePushEvent.Approval("ap-42"))

        assertTrue(shownApprovals.isEmpty())
        assertTrue(generics.isEmpty())
    }

    @Test
    fun messageFetchFailureShowsGenericNotification() = runBlocking {
        val generics = mutableListOf<String>()
        val shownMessages = mutableListOf<ConversationsActivityResponse>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Failure(ApiError.Network("timeout")) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = { shownMessages += it },
            onShowGeneric = { ch, _, _ -> generics += ch },
        )

        processor.handleEvent(KoinePushEvent.Message("msg-1"))

        assertTrue(shownMessages.isEmpty())
        assertEquals(listOf(KoineNotificationHelper.CHANNEL_MESSAGES), generics)
    }

    @Test
    fun messageFetchSuccessWithUnreadShowsTargetedNotification() = runBlocking {
        val shownMessages = mutableListOf<ConversationsActivityResponse>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = {
                ApiResult.Success(
                    ConversationsActivityResponse(
                        agents = listOf(
                            AgentConversationSummary(
                                peer = "default:alpha",
                                lastAt = "2026-12-27T20:00:00Z",
                                unread = 2,
                            ),
                        ),
                    ),
                )
            },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = { shownMessages += it },
            onShowGeneric = { _, _, _ -> },
        )

        processor.handleEvent(KoinePushEvent.Message("msg-1"))

        assertEquals(1, shownMessages.size)
        assertEquals(2, shownMessages.single().agents.single().unread)
        assertEquals("default:alpha", shownMessages.single().agents.single().peer)
    }

    @Test
    fun proposalFetchSuccessWhenOpenShowsNotificationAndWhenDecidedStaysSilent() = runBlocking {
        val sampleProposal = Proposal(
            id = "pr-100",
            agent = "team:m-ann",
            state = "open",
            reason = "Update role",
            items = listOf(ProposalItem(kind = "set_role", agent = "m-bob", role = "Ops")),
            version = "v1",
        )
        val shown = mutableListOf<Proposal>()
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchProposals = { ApiResult.Success(ProposalsOverview(open = listOf(sampleProposal))) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowProposal = { shown += it },
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Proposal("pr-100"))
        assertEquals(listOf("pr-100"), shown.map { it.id })
        assertTrue(generics.isEmpty())

        // Already decided (not in open list) -> stays silent
        processor.handleEvent(KoinePushEvent.Proposal("pr-already-decided"))
        assertEquals(1, shown.size)
        assertTrue(generics.isEmpty())
    }

    @Test
    fun proposalFetchFailureShowsGenericNotificationTaggedByProposalId() = runBlocking {
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchProposals = { ApiResult.Failure(ApiError.Network("offline")) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowProposal = {},
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Proposal("pr-200"))

        assertEquals(1, generics.size)
        assertEquals(KoineNotificationHelper.CHANNEL_PROPOSALS, generics[0].first)
        assertEquals("proposal:pr-200", generics[0].second)
    }

    @Test
    fun waitingFetchSuccessShowsWhenPresentStaysSilentWhenResolvedAndCancelsOnResolvedEvent() = runBlocking {
        val alert = WaitingAlert(
            agent = "team:m-ann",
            id = "w-42",
            kind = "unread",
            since = "2026-12-30T08:00:00Z",
            count = 2,
        )
        val shown = mutableListOf<WaitingAlert>()
        val cancelled = mutableListOf<String>()
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchWaiting = { ApiResult.Success(WaitingListResponse(listOf(alert))) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowWaiting = { shown += it },
            onCancelWaiting = { cancelled += it },
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Waiting("w-42"))
        assertEquals(listOf("w-42"), shown.map { it.id })
        assertTrue(generics.isEmpty())

        // Already resolved (not in waiting list) -> stay silent
        processor.handleEvent(KoinePushEvent.Waiting("w-gone"))
        assertEquals(1, shown.size)
        assertTrue(generics.isEmpty())

        // waiting_resolved cancels notification
        processor.handleEvent(KoinePushEvent.WaitingResolved("w-42"))
        assertEquals(listOf("w-42"), cancelled)
    }

    @Test
    fun waitingFetchStaysSilentWhenEntryIsQuiet() = runBlocking {
        val quietAlert = WaitingAlert(
            agent = "team:m-ann",
            id = "w-quiet-1",
            kind = "terminal",
            since = "2026-12-30T08:00:00Z",
            quiet = true,
        )
        val shown = mutableListOf<WaitingAlert>()
        val generics = mutableListOf<String>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchWaiting = { ApiResult.Success(WaitingListResponse(listOf(quietAlert))) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowWaiting = { shown += it },
            onShowGeneric = { ch, _, _ -> generics += ch },
        )

        processor.handleEvent(KoinePushEvent.Waiting("w-quiet-1"))
        assertTrue(shown.isEmpty())
        assertTrue(generics.isEmpty())
    }

    @Test
    fun waitingFetchFailureShowsGenericHighPriorityNotification() = runBlocking {
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchWaiting = { ApiResult.Failure(ApiError.Network("offline")) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Waiting("w-99"))
        assertEquals(1, generics.size)
        assertEquals(KoineNotificationHelper.CHANNEL_WAITING, generics[0].first)
        assertEquals("waiting:w-99", generics[0].second)
    }

    @Test
    fun unansweredFetchSuccessShowsWhenPresentAndStaysSilentWhenAbsent() = runBlocking {
        val item = UnansweredConfirmation(
            id = "un-10",
            agent = "team:m-ann",
            tool = "run_command",
            command = "cargo test",
            notRun = true,
        )
        val shown = mutableListOf<UnansweredConfirmation>()
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchUnanswered = { ApiResult.Success(UnansweredListResponse(total = 1, unanswered = listOf(item))) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowUnanswered = { shown += it },
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Unanswered("un-10"))
        assertEquals(listOf("un-10"), shown.map { it.id })
        assertTrue(generics.isEmpty())

        processor.handleEvent(KoinePushEvent.Unanswered("un-already-dismissed"))
        assertEquals(1, shown.size)
        assertTrue(generics.isEmpty())
    }

    @Test
    fun unansweredFetchFailureShowsGenericNotification() = runBlocking {
        val generics = mutableListOf<Triple<String, String?, Int>>()
        val processor = PushNotificationProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            fetchApprovals = { ApiResult.Success(emptyList()) },
            fetchConversationsActivity = { ApiResult.Success(ConversationsActivityResponse()) },
            fetchUnanswered = { ApiResult.Failure(ApiError.Network("offline")) },
            onCancelApproval = {},
            onShowApproval = {},
            onConversations = {},
            onShowGeneric = { ch, tag, id -> generics += Triple(ch, tag, id) },
        )

        processor.handleEvent(KoinePushEvent.Unanswered("un-77"))
        assertEquals(1, generics.size)
        assertEquals(KoineNotificationHelper.CHANNEL_UNANSWERED, generics[0].first)
        assertEquals("unanswered:un-77", generics[0].second)
    }
}
