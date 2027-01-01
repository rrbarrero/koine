package dev.koine.android.data.launch

import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Invented data. */
class FrequentLogicTest {

    private val session = LauncherSession(name = "s1", client = "claude", project = "/w/web", startedAt = "2027-01-01T08:00:00Z")
    private val launcher = LauncherInfo(id = "team:l-box", host = "box", terminal = "view", clients = listOf("codex"), projects = listOf("/w/api"), sessions = listOf(session))
    private val spot = FrequentSpot(launcher = "team:l-box", host = "box", client = "claude", project = "/w/web", agent = "team:m-1", online = true)

    @Test
    fun anOpenOneLeadsToItsTerminalElseToItsChat() {
        val open = spot.copy(session = session)
        assertNull(FrequentLogic.targetOf(spot, listOf(launcher)))
        assertEquals(SpotTarget.Terminal("team:l-box", "s1"), FrequentLogic.targetOf(open, listOf(launcher)))
        assertEquals(SpotTarget.Chat("team:m-1"), FrequentLogic.targetOf(open, listOf(launcher.copy(terminal = "off"))))
        assertEquals(SpotTarget.Chat("team:m-1"), FrequentLogic.targetOf(open, emptyList()))
        assertNull(FrequentLogic.targetOf(open.copy(agent = null), emptyList()))
    }

    @Test
    fun theOneATapOpenedIsNeverOneFromBefore() {
        val second = session.copy(name = "s2")
        val both = listOf(launcher.copy(sessions = listOf(session, second, session.copy(name = "s3", project = "/w/api"))))
        assertEquals("s2", FrequentLogic.newSession(spot, both, setOf("s1"))?.name)
        assertNull(FrequentLogic.newSession(spot, both, setOf("s1", "s2")))
        assertNull(FrequentLogic.newSession(spot, listOf(launcher), setOf("s1")))
    }

    @Test
    fun onlyNotDoneIsARefusal() {
        assertEquals("no such folder", FrequentLogic.refusal("Not done: no such folder"))
        assertNull(FrequentLogic.refusal("Opened claude in web."))
    }

    @Test
    fun theFormKeepsAFolderTheLauncherNoLongerLists() {
        val offered = FrequentLogic.offering(listOf(launcher), SessionPrefill("team:l-box", "claude", "/w/web")).single()
        assertEquals(listOf("/w/web", "/w/api"), offered.projects)
        assertEquals(listOf("codex", "claude"), offered.clients)
        assertEquals(listOf(launcher), FrequentLogic.offering(listOf(launcher), null))
    }

    @Test
    fun namesAndTimes() {
        assertEquals("web", FrequentLogic.projectName("/w/web/"))
        assertEquals("web", FrequentLogic.projectName("C:\\w\\web"))
        assertEquals("/", FrequentLogic.projectName("/"))
        assertEquals("Torre", FrequentLogic.machine(spot, mapOf("box" to "Torre")))
        assertEquals("l-box", FrequentLogic.machine(spot.copy(host = ""), emptyMap()))
        assertEquals(125L, FrequentLogic.openMinutes("2027-01-01T08:00:00Z", 1798790400000L + 125 * 60_000))
        assertNull(FrequentLogic.openMinutes("", 0))
    }
}
