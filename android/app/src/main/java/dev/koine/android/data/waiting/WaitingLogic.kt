package dev.koine.android.data.waiting

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.WaitingAlert
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter

enum class WatchCapability {
    Unread,
    Undelivered,
    Terminal,
    OlderBridge,
}

/**
 * Pure helpers for waiting-agent alerts (API contract 6.2).
 */
object WaitingLogic {

    private val TIME_ONLY_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")
    private val DATE_TIME_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

    fun waitsForAgent(waiting: List<WaitingAlert>, agentIdentity: String): List<WaitingAlert> =
        waiting.filter { it.agent == agentIdentity }

    fun activeWaitingAlerts(waiting: List<WaitingAlert>): List<WaitingAlert> =
        waiting.filterNot { it.quiet }

    fun watchCapability(card: AgentCard?): WatchCapability {
        val watches = card?.watches.orEmpty()
        return when {
            "unread" in watches -> WatchCapability.Unread
            "undelivered" in watches -> WatchCapability.Undelivered
            "terminal" in watches -> WatchCapability.Terminal
            else -> WatchCapability.OlderBridge
        }
    }

    /**
     * Formats [sinceIso] as HH:mm if on the same local date as [nowMs],
     * otherwise yyyy-MM-dd HH:mm. Returns [sinceIso] unchanged if unparseable.
     */
    fun formatSince(
        sinceIso: String,
        nowMs: Long = System.currentTimeMillis(),
        zoneId: ZoneId = ZoneId.systemDefault(),
    ): String {
        if (sinceIso.isBlank()) return ""
        return runCatching {
            val instant = Instant.parse(sinceIso)
            val zoned = instant.atZone(zoneId)
            val today = LocalDate.ofInstant(Instant.ofEpochMilli(nowMs), zoneId)
            if (zoned.toLocalDate() == today) {
                TIME_ONLY_FMT.format(zoned)
            } else {
                DATE_TIME_FMT.format(zoned)
            }
        }.getOrDefault(sinceIso)
    }

    fun resolveMachineLabel(
        agentIdentity: String,
        cards: Map<String, AgentCard>,
        hostLabels: Map<String, String>,
    ): String? {
        val rawHost = cards[agentIdentity]?.host?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return hostLabels[rawHost]?.trim()?.takeIf { it.isNotEmpty() } ?: rawHost
    }
}
