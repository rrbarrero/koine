package dev.koine.android.data.launch

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession

/**
 * Pure, testable logic for opening client sessions via host launchers.
 */
object LaunchLogic {

    /** Default wait window before reporting that the launcher/agent did not respond in time. */
    const val OPEN_TIMEOUT_MS: Long = 45_000L

    /**
     * Resolves a launcher's machine name using the panel's host labels when configured,
     * falling back to the detected host name or launcher id.
     */
    fun machineLabel(launcher: LauncherInfo, hostLabels: Map<String, String>): String {
        val host = launcher.host.trim()
        if (host.isNotEmpty()) {
            val label = hostLabels[host]?.trim()
            if (!label.isNullOrEmpty()) return label
            return host
        }
        return launcher.id
    }

    /**
     * Filters a launcher's project list by a case-insensitive search query.
     * Matches any path segment or full path substring; preserves original order.
     */
    fun filterProjects(projects: List<String>, query: String): List<String> {
        val trimmed = query.trim().lowercase()
        if (trimmed.isEmpty()) return projects
        val terms = trimmed.split(Regex("\\s+")).filter { it.isNotEmpty() }
        return projects.filter { project ->
            val lower = project.lowercase()
            terms.all { term -> lower.contains(term) }
        }
    }

    /**
     * Picks the best selected launcher id when the launchers list refreshes.
     * Keeps the current selection if still online; otherwise picks the first sorted launcher.
     */
    fun reconcileSelectedLauncher(
        currentId: String?,
        launchers: List<LauncherInfo>,
        hostLabels: Map<String, String>,
    ): String? {
        if (launchers.isEmpty()) return null
        if (currentId != null && launchers.any { it.id == currentId }) return currentId
        return launchers.sortedBy { machineLabel(it, hostLabels).lowercase() }.first().id
    }

    /**
     * Picks the best selected client/project for a launcher, keeping the previous value if offered.
     */
    fun reconcileSelection(current: String?, offered: List<String>): String? {
        if (offered.isEmpty()) return null
        if (current != null && current in offered) return current
        return offered.first()
    }

    /**
     * Whether a launcher's reply message to a Start command indicates an error rather than success.
     * Launchers reply `"Opened <client> in <project> ..."` on success and a human-readable
     * reason (e.g. `"codex is already open in ..."`, `"<project> does not exist..."`) on refusal.
     */
    fun isLauncherErrorReply(replyText: String): Boolean {
        val trimmed = replyText.trim()
        if (trimmed.isEmpty()) return false
        return !trimmed.startsWith("Opened ", ignoreCase = true)
    }

    /**
     * Finds a newly connected online agent card matching a pending session open request.
     */
    fun findMatchingAgent(
        pending: PendingSessionOpen,
        cards: Map<String, AgentCard>,
    ): AgentCard? {
        val expectedHost = pending.host.trim().lowercase()
        val expectedClient = pending.client.trim().lowercase()
        val expectedProject = normalizePath(pending.project)
        val expectedNamespace = pending.launcherId.substringBefore(':', "default")

        val candidates = cards.values.filter { card ->
            card.online &&
                card.namespace == expectedNamespace &&
                card.host.trim().lowercase() == expectedHost &&
                card.kind.trim().lowercase() == expectedClient &&
                pathsMatch(card.cwd, expectedProject)
        }
        // Prefer an agent that was NOT already online before the launch request.
        return candidates.firstOrNull { it.identity !in pending.baselineOnlineAgentIds }
            ?: candidates.firstOrNull()
    }

    /**
     * Evaluates the current status of a pending session open request given the latest
     * launchers list, live agent cards, optional launcher reply message, and current time.
     */
    fun evaluatePendingOpen(
        pending: PendingSessionOpen,
        launchers: List<LauncherInfo>,
        cards: Map<String, AgentCard>,
        replyMessage: ChatMessage?,
        nowMs: Long,
        timeoutMs: Long = OPEN_TIMEOUT_MS,
    ): SessionOpenStatus {
        // 1. Check if the launcher explicitly replied with an error to our Start command.
        if (replyMessage != null &&
            replyMessage.direction == "received" &&
            replyMessage.inReplyTo == pending.commandMessageId
        ) {
            if (isLauncherErrorReply(replyMessage.text)) {
                return SessionOpenStatus.LauncherError(replyMessage.text.trim())
            }
        }

        // 2. Check if the new agent already connected (gives us direct chat navigation).
        val matchingAgent = findMatchingAgent(pending, cards)
        val matchingNewAgent = matchingAgent?.takeIf { it.identity !in pending.baselineOnlineAgentIds }
        if (matchingNewAgent != null) {
            return SessionOpenStatus.Opened(
                agentIdentity = matchingNewAgent.identity,
                agentDisplayName = matchingNewAgent.displayName,
                sessionName = findNewSession(pending, launchers)?.name,
            )
        }

        // 3. Check if the session appeared in the launcher's open sessions list.
        val launcher = launchers.firstOrNull { it.id == pending.launcherId }
        if (launcher == null) {
            return SessionOpenStatus.LauncherDisconnected
        }

        val newSession = findNewSession(pending, launchers)
        if (newSession != null) {
            return SessionOpenStatus.Opened(
                agentIdentity = matchingAgent?.identity,
                agentDisplayName = matchingAgent?.displayName,
                sessionName = newSession.name,
            )
        }

        // 4. Timeout check.
        if (nowMs - pending.startedAtMs >= timeoutMs) {
            return SessionOpenStatus.TimedOut
        }

        return SessionOpenStatus.Opening
    }

    private fun findNewSession(
        pending: PendingSessionOpen,
        launchers: List<LauncherInfo>,
    ): LauncherSession? {
        val launcher = launchers.firstOrNull { it.id == pending.launcherId } ?: return null
        val expectedClient = pending.client.trim().lowercase()
        val expectedProject = normalizePath(pending.project)
        return launcher.sessions.firstOrNull { session ->
            session.name !in pending.baselineSessionNames &&
                session.client.trim().lowercase() == expectedClient &&
                pathsMatch(session.project, expectedProject)
        }
    }

    private fun normalizePath(path: String): String =
        path.trim().trimEnd('/').lowercase()

    private fun pathsMatch(actual: String, normalizedExpected: String): Boolean {
        val normActual = normalizePath(actual)
        if (normActual.isEmpty() || normalizedExpected.isEmpty()) return false
        return normActual == normalizedExpected
    }
}

data class PendingSessionOpen(
    val commandMessageId: String,
    val launcherId: String,
    val host: String,
    val client: String,
    val project: String,
    val startedAtMs: Long,
    val baselineSessionNames: Set<String>,
    val baselineOnlineAgentIds: Set<String>,
)

sealed interface SessionOpenStatus {
    data object Opening : SessionOpenStatus
    data class Opened(
        val agentIdentity: String?,
        val agentDisplayName: String?,
        val sessionName: String?,
    ) : SessionOpenStatus

    data class LauncherError(val reason: String) : SessionOpenStatus
    data object LauncherDisconnected : SessionOpenStatus
    data object TimedOut : SessionOpenStatus
}
