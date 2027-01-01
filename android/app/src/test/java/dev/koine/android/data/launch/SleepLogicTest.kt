package dev.koine.android.data.launch

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/** Invented data. */
class SleepLogicTest {

    private val now = Instant.parse("2026-12-01T10:00:00Z").toEpochMilli()
    private val card = AgentCard(id = "a", namespace = "team", kind = "opencode", host = "box", cwd = "/work/app")
    private val session = LauncherSession("koine-1", "opencode", "/work/app", "2026-12-01T08:00:00Z")
    private val launcher = LauncherInfo("team:box-launcher", "box", sessions = listOf(session), features = listOf("wake"))

    private fun asleep(card: AgentCard? = this.card, launcher: LauncherInfo = this.launcher) =
        SleepLogic.sleeping(card, listOf(launcher), now)

    @Test
    fun `an offline OpenCode agent whose session is open is asleep`() {
        assertEquals(session, asleep()!!.session)
        assertTrue(asleep()!!.canWake)
        assertFalse(asleep(launcher = launcher.copy(features = emptyList()))!!.canWake)
    }

    @Test
    fun `nobody else is`() {
        assertNull(asleep(null))
        assertNull(asleep(card.copy(online = true)))
        assertNull(asleep(card.copy(kind = "codex")))
        assertNull(asleep(card.copy(host = "other")))
        assertNull(asleep(card.copy(namespace = "other")))
        assertNull(asleep(card.copy(cwd = "/work/web")))
        assertNull(asleep(launcher = launcher.copy(sessions = listOf(session.copy(client = "codex")))))
    }

    @Test
    fun `one just opened has yet to connect`() {
        fun at(started: String) = asleep(launcher = launcher.copy(sessions = listOf(session.copy(startedAt = started))))
        assertNull(at("2026-12-01T09:59:30Z"))
        assertNull(at(""))
        assertEquals("koine-1", at("2026-12-01T09:58:59Z")!!.session.name)
    }
}
