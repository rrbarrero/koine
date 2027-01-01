package dev.koine.android.data.approvals

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import kotlinx.serialization.Serializable

/** Whether what an agent asks reaches the operator. */
@Serializable
data class ApprovalPolicy(
    val managed: Boolean = false,
    /** Conversations with a choice of their own. Setting the whole agent removes them. */
    val conversations: Map<String, Boolean> = emptyMap(),
)

/** [conversation] goes as `null`: the app only sets the whole agent. */
@Serializable
data class SetManagedRequest(val managed: Boolean)

/** Requests of an agent that stayed in its terminal. */
@Serializable
data class UnseenRequests(val agent: String, val count: Int = 0, val first: String = "", val last: String = "")

@Serializable
data class UnseenResponse(val unseen: List<UnseenRequests> = emptyList())

enum class ManagementAvailability { Hidden, Available, ClaudeNeedsHook }

/** What is lost by changing it, to be said before. */
data class ManagementWarning(val conversations: Int, val pending: Int) {
    val needed: Boolean get() = conversations > 0 || pending > 0
}

object ManagementLogic {

    fun availability(card: AgentCard?, record: AdminAgentRecord?): ManagementAvailability = when {
        card == null || record?.enabled != true -> ManagementAvailability.Hidden
        card.kind in card.approvals -> ManagementAvailability.Available
        card.kind == "claude" -> ManagementAvailability.ClaudeNeedsHook
        else -> ManagementAvailability.Hidden
    }

    /** Turning it off withdraws what is open: it is answered in the agent's terminal. */
    fun warning(agent: String, policy: ApprovalPolicy, turnOn: Boolean, approvals: List<ApprovalItem>) = ManagementWarning(
        conversations = policy.conversations.size,
        pending = if (turnOn) 0 else approvals.count { it.agent == agent },
    )
}
