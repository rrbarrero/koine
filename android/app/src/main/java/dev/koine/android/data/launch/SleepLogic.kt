package dev.koine.android.data.launch

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import java.time.Instant

/** The launcher and the open session of an agent that is asleep. */
data class Sleeping(val launcher: LauncherInfo, val session: LauncherSession) {
    val canWake: Boolean get() = "wake" in launcher.features
}

/** OpenCode closes koine in a session nobody uses, with its window open (contract 5.7). */
object SleepLogic {

    /** One just opened has yet to connect. */
    private const val CONNECTS_IN_MS = 60_000L

    fun sleeping(card: AgentCard?, launchers: List<LauncherInfo>, nowMs: Long): Sleeping? {
        if (card == null || card.online || card.kind != "opencode") return null
        for (launcher in launchers) {
            if (launcher.host != card.host || launcher.id.substringBefore(':') != card.namespace) continue
            val session = launcher.sessions.firstOrNull { it.client == card.kind && it.project == card.cwd } ?: continue
            val opened = runCatching { Instant.parse(session.startedAt).toEpochMilli() }.getOrNull() ?: continue
            if (nowMs - opened >= CONNECTS_IN_MS) return Sleeping(launcher, session)
        }
        return null
    }
}
