package dev.koine.android.data.launch

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentTerminalLogicTest {

    private fun card(
        id: String,
        namespace: String = "acme",
        kind: String = "claude",
        host: String = "devbox-1",
        cwd: String = "/workspace/app",
        online: Boolean = true,
        since: String = "2026-12-30T10:00:00Z",
    ) = AgentCard(
        id = id,
        namespace = namespace,
        kind = kind,
        host = host,
        cwd = cwd,
        online = online,
        since = since,
    )

    private fun launcher(
        id: String = "devbox-1-launcher",
        host: String = "devbox-1",
        terminal: String? = "control",
        sessions: List<LauncherSession> = emptyList(),
    ) = LauncherInfo(
        id = id,
        host = host,
        terminal = terminal,
        sessions = sessions,
    )

    @Test
    fun matchesSingleControlSession() {
        val agent = card(id = "atlas", kind = "claude", cwd = "/workspace/billing")
        val l = launcher(
            terminal = "control",
            sessions = listOf(
                LauncherSession(name = "koine-claude-billing-1", client = "claude", project = "/workspace/billing"),
                LauncherSession(name = "koine-codex-billing-2", client = "codex", project = "/workspace/billing"),
            ),
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(agent.identity to agent),
            adminAgents = emptyList(),
            launchers = listOf(l),
        )

        assertTrue(result is TerminalAvailability.Available)
        val avail = result as TerminalAvailability.Available
        assertFalse(avail.isViewOnly)
        assertEquals(1, avail.matches.size)
        assertEquals("koine-claude-billing-1", avail.matches.first().session.name)
        assertEquals("devbox-1-launcher", avail.matches.first().launcher.id)
    }

    @Test
    fun matchesSingleViewOnlySession() {
        val agent = card(id = "atlas", kind = "claude", cwd = "/workspace/billing")
        val l = launcher(
            terminal = "view",
            sessions = listOf(
                LauncherSession(name = "koine-claude-billing-1", client = "claude", project = "/workspace/billing"),
            ),
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(agent.identity to agent),
            adminAgents = emptyList(),
            launchers = listOf(l),
        )

        assertTrue(result is TerminalAvailability.Available)
        val avail = result as TerminalAvailability.Available
        assertTrue(avail.isViewOnly)
        assertTrue(avail.matches.first().isViewOnly)
    }

    @Test
    fun matchesMultipleSessionsAndMixedPermissions() {
        val agent = card(id = "atlas", kind = "claude", cwd = "/workspace/billing")
        val l1 = launcher(
            id = "devbox-1-launcher-a",
            terminal = "view",
            sessions = listOf(
                LauncherSession(name = "sess-1", client = "claude", project = "/workspace/billing"),
            ),
        )
        val l2 = launcher(
            id = "devbox-1-launcher-b",
            terminal = "control",
            sessions = listOf(
                LauncherSession(name = "sess-2", client = "claude", project = "/workspace/billing"),
            ),
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(agent.identity to agent),
            adminAgents = emptyList(),
            launchers = listOf(l1, l2),
        )

        assertTrue(result is TerminalAvailability.Available)
        val avail = result as TerminalAvailability.Available
        assertFalse(avail.isViewOnly)
        assertEquals(listOf("sess-1", "sess-2"), avail.matches.map { it.session.name })
    }

    @Test
    fun returnsAgentOfflineWhenOfflineOrNull() {
        val offline = card(id = "atlas", online = false)
        val l = launcher(
            sessions = listOf(
                LauncherSession(name = "s1", client = "claude", project = "/workspace/app"),
            ),
        )
        assertEquals(
            TerminalAvailability.AgentOffline,
            AgentTerminalLogic.evaluate(offline, mapOf(offline.identity to offline), emptyList(), listOf(l)),
        )
        assertEquals(
            TerminalAvailability.AgentOffline,
            AgentTerminalLogic.evaluate(null, emptyMap(), emptyList(), listOf(l)),
        )
    }

    @Test
    fun returnsTerminalDisabledWhenLauncherDoesNotExposeTerminals() {
        val agent = card(id = "atlas")
        val l = launcher(
            terminal = null,
            sessions = listOf(
                LauncherSession(name = "s1", client = "claude", project = "/workspace/app"),
            ),
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(agent.identity to agent),
            adminAgents = emptyList(),
            launchers = listOf(l),
        )
        assertEquals(TerminalAvailability.TerminalDisabled, result)
        assertTrue(AgentTerminalLogic.agentTerminals(agent, mapOf(agent.identity to agent), emptyList(), listOf(l)).isEmpty())
    }

    @Test
    fun returnsNotOpenedByKoineWhenNoMatchingSessionOrEmptyCwd() {
        val agent = card(id = "atlas", cwd = "/workspace/other")
        val l = launcher(
            sessions = listOf(
                LauncherSession(name = "s1", client = "claude", project = "/workspace/app"),
            ),
        )
        assertEquals(
            TerminalAvailability.NotOpenedByKoine,
            AgentTerminalLogic.evaluate(agent, mapOf(agent.identity to agent), emptyList(), listOf(l)),
        )

        val noCwd = card(id = "atlas", cwd = "")
        assertEquals(
            TerminalAvailability.NotOpenedByKoine,
            AgentTerminalLogic.evaluate(noCwd, mapOf(noCwd.identity to noCwd), emptyList(), listOf(l)),
        )
    }

    @Test
    fun returnsLauncherOfflineWhenOnlyOfflineLauncherExistsOnMachine() {
        val agent = card(id = "atlas", host = "devbox-1")
        val offlineLauncherCard = card(
            id = "devbox-1-launcher",
            kind = "launcher",
            host = "devbox-1",
            cwd = "/home/dev",
            online = false,
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(
                agent.identity to agent,
                offlineLauncherCard.identity to offlineLauncherCard,
            ),
            adminAgents = emptyList(),
            launchers = emptyList(),
        )
        assertEquals(TerminalAvailability.LauncherOffline, result)
    }

    @Test
    fun matchesAcrossHostRenameViaSharedMachineId() {
        val agent = card(
            id = "atlas",
            host = "devbox-new",
            cwd = "/workspace/app",
            since = "2026-12-30T11:00:00Z",
        )
        val launcherCard = card(
            id = "devbox-launcher",
            kind = "launcher",
            host = "devbox-old",
            cwd = "/home/dev",
            online = true,
            since = "2026-12-30T09:00:00Z",
        )
        val l = launcher(
            id = "acme:devbox-launcher",
            host = "devbox-old",
            terminal = "control",
            sessions = listOf(
                LauncherSession(name = "s-renamed", client = "claude", project = "/workspace/app"),
            ),
        )
        val admin = listOf(
            AdminAgentRecord(id = agent.identity, namespace = "acme", agentId = "atlas", machine = "m-1"),
            AdminAgentRecord(id = launcherCard.identity, namespace = "acme", agentId = "devbox-launcher", machine = "m-1"),
        )

        val result = AgentTerminalLogic.evaluate(
            card = agent,
            cards = mapOf(agent.identity to agent, launcherCard.identity to launcherCard),
            adminAgents = admin,
            launchers = listOf(l),
        )

        assertTrue(result is TerminalAvailability.Available)
        assertEquals("s-renamed", (result as TerminalAvailability.Available).matches.first().session.name)
    }

    @Test
    fun buildsAndEncodesTerminalUrlProperly() {
        assertEquals(
            "https://bus.example.com/#/terminal/acme%3Adev%20launcher/sess%2Fname%231%3F",
            AgentTerminalLogic.buildTerminalUrl(
                serverUrl = "https://bus.example.com///",
                launcherId = "acme:dev launcher",
                sessionName = "sess/name#1?",
            ),
        )
        assertEquals(
            "",
            AgentTerminalLogic.buildTerminalUrl("   ", "launcher-1", "sess-1"),
        )
        assertEquals(
            "a-z_0.9!~*'()",
            AgentTerminalLogic.encodeUriComponent("a-z_0.9!~*'()"),
        )
        assertEquals(
            "caf%C3%A9%20%25",
            AgentTerminalLogic.encodeUriComponent("café %"),
        )
    }
}
