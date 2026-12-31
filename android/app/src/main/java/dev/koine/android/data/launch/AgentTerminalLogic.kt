package dev.koine.android.data.launch

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import java.nio.charset.StandardCharsets
import java.time.Instant

data class AgentTerminalMatch(
    val launcher: LauncherInfo,
    val session: LauncherSession,
) {
    val isViewOnly: Boolean
        get() = launcher.terminal == "view"
}

sealed interface TerminalAvailability {
    /** Agent is offline; no live console session can be attached. */
    data object AgentOffline : TerminalAvailability

    /** At least one matching koine session is available on a launcher with terminal view/control. */
    data class Available(val matches: List<AgentTerminalMatch>) : TerminalAvailability {
        val isViewOnly: Boolean
            get() = matches.isNotEmpty() && matches.all { it.isViewOnly }
    }

    /** The agent's machine has a launcher, but it is currently offline. */
    data object LauncherOffline : TerminalAvailability

    /** A matching koine session exists, but its launcher does not expose terminals. */
    data object TerminalDisabled : TerminalAvailability

    /** No matching session was opened by koine on this machine's launcher(s). */
    data object NotOpenedByKoine : TerminalAvailability
}

/**
 * Pure, testable port of the panel's `hostEntries` + `agentTerminals` rules
 * (`crates/koined/web/app.js`) for matching an agent to its koine launcher terminal session(s)
 * and building the panel terminal URL.
 */
object AgentTerminalLogic {

    private data class Row(
        val identity: String,
        val namespace: String,
        val host: String,
        val kind: String,
        val online: Boolean,
        val sinceMs: Long,
        val machineId: String?,
    )

    private data class MachinePlacement(
        val main: String,
        val hosts: Set<String>,
    )

    private class HostEntry(
        val host: String,
        val rows: MutableList<Row> = mutableListOf(),
        val hosts: MutableList<String> = mutableListOf(host),
        val launchers: MutableList<LauncherInfo> = mutableListOf(),
    )

    /**
     * Evaluates whether a console can be opened for [card] using the exact same
     * host-entry and session-matching rules as `agentTerminals` in `crates/koined/web/app.js`.
     */
    fun evaluate(
        card: AgentCard?,
        cards: Map<String, AgentCard>,
        adminAgents: List<AdminAgentRecord>,
        launchers: List<LauncherInfo>,
    ): TerminalAvailability {
        if (card == null || !card.online) {
            return TerminalAvailability.AgentOffline
        }
        if (card.cwd.isEmpty()) {
            return TerminalAvailability.NotOpenedByKoine
        }

        val entry = findAgentEntry(card, cards, adminAgents, launchers)
            ?: return TerminalAvailability.NotOpenedByKoine

        if (entry.launchers.isEmpty()) {
            val hasOfflineLauncher = entry.rows.any { it.kind == "launcher" && !it.online } ||
                cards.values.any { c ->
                    c.kind == "launcher" && !c.online && c.host.isNotEmpty() && c.host in entry.hosts
                }
            return if (hasOfflineLauncher) {
                TerminalAvailability.LauncherOffline
            } else {
                TerminalAvailability.NotOpenedByKoine
            }
        }

        val usableMatches = mutableListOf<AgentTerminalMatch>()
        var hasDisabledMatch = false

        for (launcher in entry.launchers) {
            val matchingSessions = launcher.sessions.filter { s ->
                s.client == card.kind && s.project == card.cwd
            }
            if (matchingSessions.isEmpty()) continue
            if (launcher.terminal == "view" || launcher.terminal == "control") {
                for (session in matchingSessions) {
                    usableMatches.add(AgentTerminalMatch(launcher = launcher, session = session))
                }
            } else {
                hasDisabledMatch = true
            }
        }

        return when {
            usableMatches.isNotEmpty() -> TerminalAvailability.Available(usableMatches)
            hasDisabledMatch -> TerminalAvailability.TerminalDisabled
            else -> TerminalAvailability.NotOpenedByKoine
        }
    }

    /**
     * Returns the exact matches from `agentTerminals` in `crates/koined/web/app.js`.
     */
    fun agentTerminals(
        card: AgentCard?,
        cards: Map<String, AgentCard>,
        adminAgents: List<AdminAgentRecord>,
        launchers: List<LauncherInfo>,
    ): List<AgentTerminalMatch> {
        return when (val result = evaluate(card, cards, adminAgents, launchers)) {
            is TerminalAvailability.Available -> result.matches
            else -> emptyList()
        }
    }

    /**
     * Builds `<server>/#/terminal/<encodedLauncherId>/<encodedSessionName>`.
     */
    fun buildTerminalUrl(
        serverUrl: String,
        launcherId: String,
        sessionName: String,
    ): String {
        val base = serverUrl.trim().trimEnd('/')
        if (base.isEmpty()) return ""
        return "$base/#/terminal/${encodeUriComponent(launcherId)}/${encodeUriComponent(sessionName)}"
    }

    /**
     * UTF-8 percent-encoding matching JavaScript `encodeURIComponent`.
     */
    fun encodeUriComponent(value: String): String {
        val bytes = value.toByteArray(StandardCharsets.UTF_8)
        val out = StringBuilder(bytes.size)
        for (b in bytes) {
            val c = b.toInt() and 0xFF
            if (isUnreservedUriComponentChar(c)) {
                out.append(c.toChar())
            } else {
                out.append('%')
                out.append(HEX_CHARS[(c ushr 4) and 0x0F])
                out.append(HEX_CHARS[c and 0x0F])
            }
        }
        return out.toString()
    }

    private fun isUnreservedUriComponentChar(c: Int): Boolean {
        return (c in 'A'.code..'Z'.code) ||
            (c in 'a'.code..'z'.code) ||
            (c in '0'.code..'9'.code) ||
            c == '-'.code ||
            c == '_'.code ||
            c == '.'.code ||
            c == '!'.code ||
            c == '~'.code ||
            c == '*'.code ||
            c == '\''.code ||
            c == '('.code ||
            c == ')'.code
    }

    private fun findAgentEntry(
        targetCard: AgentCard,
        cards: Map<String, AgentCard>,
        adminAgents: List<AdminAgentRecord>,
        launchers: List<LauncherInfo>,
    ): HostEntry? {
        val allCards = if (targetCard.identity in cards) {
            cards
        } else {
            cards + (targetCard.identity to targetCard)
        }
        val adminById = adminAgents.associateBy { it.id }

        val rows = allCards.values.map { c ->
            val machine = adminById[c.identity]?.machine?.takeIf { it.isNotBlank() }
            Row(
                identity = c.identity,
                namespace = c.namespace,
                host = c.host,
                kind = c.kind,
                online = c.online,
                sinceMs = parseIsoMillis(c.since),
                machineId = machine?.let { "${c.namespace}:$it" },
            )
        }

        // Group rows by machineId and compute machineHosts (matching app.js)
        val byMachine = LinkedHashMap<String, MutableList<Row>>()
        for (r in rows) {
            val mid = r.machineId ?: continue
            byMachine.getOrPut(mid) { mutableListOf() }.add(r)
        }
        val placed = HashMap<String, MachinePlacement>(byMachine.size)
        for ((mid, mine) in byMachine) {
            placed[mid] = machineHosts(mine)
        }

        val entries = LinkedHashMap<String, HostEntry>()
        fun at(host: String): HostEntry = entries.getOrPut(host) { HostEntry(host) }

        for (r in rows) {
            val place = r.machineId?.let { placed[it] }
            val hostKey = if (place == null || r.host in place.hosts) r.host else place.main
            at(hostKey).rows.add(r)
        }

        // Earlier hosts claimed by the entry with the latest agent on that host
        val claims = LinkedHashMap<String, Pair<HostEntry, Long>>()
        for (e in entries.values) {
            for (r in e.rows) {
                if (r.host.isEmpty() || r.host in entries) continue
                val held = claims[r.host]
                if (held == null || r.sinceMs > held.second) {
                    claims[r.host] = e to r.sinceMs
                }
            }
        }
        claims.entries
            .sortedByDescending { it.value.second }
            .forEach { (host, pair) ->
                if (host !in pair.first.hosts) {
                    pair.first.hosts.add(host)
                }
            }

        // Attach launchers to entries using app.js priority:
        // 1. entry containing a row with id === launcher.id
        // 2. entry whose hosts include launcher.host
        // 3. entry created at launcher.host
        for (l in launchers) {
            val list = entries.values.toList()
            val entry = list.firstOrNull { e -> e.rows.any { it.identity == l.id } }
                ?: list.firstOrNull { e -> l.host.isNotEmpty() && l.host in e.hosts }
                ?: l.host.takeIf { it.isNotEmpty() }?.let { at(it) }
            entry?.launchers?.add(l)
        }

        return entries.values.firstOrNull { e -> e.rows.any { it.identity == targetCard.identity } }
    }

    private fun machineHosts(rows: List<Row>): MachinePlacement {
        val reporting = rows.filter { it.host.isNotEmpty() }
        val online = reporting.filter { it.online }
        val agents = online.filter { it.kind != "launcher" }
        val deciding = agents.ifEmpty { online }
        if (deciding.isEmpty()) {
            val main = (latestRow(reporting) ?: rows.first()).host
            return MachinePlacement(main = main, hosts = setOf(main))
        }
        val hosts = deciding.mapTo(LinkedHashSet()) { it.host }
        val main = latestRow(deciding)!!.host
        return MachinePlacement(main = main, hosts = hosts)
    }

    private fun latestRow(rows: List<Row>): Row? {
        var best: Row? = null
        for (r in rows) {
            if (best == null ||
                r.sinceMs > best.sinceMs ||
                (r.sinceMs == best.sinceMs && r.host < best.host)
            ) {
                best = r
            }
        }
        return best
    }

    private fun parseIsoMillis(iso: String): Long {
        if (iso.isBlank()) return 0L
        return runCatching { Instant.parse(iso).toEpochMilli() }.getOrDefault(0L)
    }

    private val HEX_CHARS = charArrayOf(
        '0', '1', '2', '3', '4', '5', '6', '7',
        '8', '9', 'A', 'B', 'C', 'D', 'E', 'F',
    )
}
