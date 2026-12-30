package dev.koine.android.data.launch

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LaunchLogicTest {

    private val sampleLauncher = LauncherInfo(
        id = "default:cachyos-launcher",
        host = "cachyos",
        clients = listOf("claude", "codex", "opencode"),
        projects = listOf(
            "/workspace/rust/koine",
            "/workspace/python/analytics",
            "/workspace/web/portal",
        ),
        sessions = listOf(
            LauncherSession(
                name = "koine-claude-existing",
                client = "claude",
                project = "/workspace/rust/koine",
                startedAt = "2026-12-29T10:00:00Z",
            ),
        ),
    )

    @Test
    fun machineLabelPrefersHostLabelAndFallsBackToHostOrId() {
        assertEquals(
            "Workstation",
            LaunchLogic.machineLabel(sampleLauncher, mapOf("cachyos" to "Workstation")),
        )
        assertEquals(
            "cachyos",
            LaunchLogic.machineLabel(sampleLauncher, mapOf("cachyos" to "   ")),
        )
        assertEquals(
            "cachyos",
            LaunchLogic.machineLabel(sampleLauncher, emptyMap()),
        )
        assertEquals(
            "default:bare-launcher",
            LaunchLogic.machineLabel(LauncherInfo(id = "default:bare-launcher", host = ""), emptyMap()),
        )
    }

    @Test
    fun filterProjectsSupportsMultiTermCaseInsensitiveSearch() {
        val projects = (1..35).map { "/workspace/team-$it/service-${if (it % 2 == 0) "api" else "web"}" }
        assertEquals(35, LaunchLogic.filterProjects(projects, "").size)
        assertEquals(
            listOf("/workspace/team-12/service-api"),
            LaunchLogic.filterProjects(projects, "TEAM-12 api"),
        )
        assertTrue(LaunchLogic.filterProjects(projects, "nonexistent").isEmpty())
    }

    @Test
    fun evaluatePendingOpenDetectsNewSessionAndAgentConnection() {
        val pending = PendingSessionOpen(
            commandMessageId = "cmd-1",
            launcherId = sampleLauncher.id,
            host = "cachyos",
            client = "codex",
            project = "/workspace/rust/koine",
            startedAtMs = 1_000L,
            baselineSessionNames = setOf("koine-claude-existing"),
            baselineOnlineAgentIds = setOf("default:cachyos-claude-koine"),
        )

        // Initially still opening
        assertEquals(
            SessionOpenStatus.Opening,
            LaunchLogic.evaluatePendingOpen(
                pending = pending,
                launchers = listOf(sampleLauncher),
                cards = emptyMap(),
                replyMessage = null,
                nowMs = 5_000L,
            ),
        )

        // Session appears in launcher before agent connects
        val updatedLauncher = sampleLauncher.copy(
            sessions = sampleLauncher.sessions + LauncherSession(
                name = "koine-codex-koine",
                client = "codex",
                project = "/workspace/rust/koine",
                startedAt = "2026-12-29T10:05:00Z",
            ),
        )
        val openedBySession = LaunchLogic.evaluatePendingOpen(
            pending = pending,
            launchers = listOf(updatedLauncher),
            cards = emptyMap(),
            replyMessage = null,
            nowMs = 6_000L,
        )
        assertEquals(
            SessionOpenStatus.Opened(
                agentIdentity = null,
                agentDisplayName = null,
                sessionName = "koine-codex-koine",
            ),
            openedBySession,
        )

        // Matching new agent connects -> provides chat identity
        val newCard = AgentCard(
            id = "cachyos-codex-koine",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            cwd = "/workspace/rust/koine/",
            alias = "prism",
            online = true,
        )
        val openedByAgent = LaunchLogic.evaluatePendingOpen(
            pending = pending,
            launchers = listOf(updatedLauncher),
            cards = mapOf(newCard.identity to newCard),
            replyMessage = null,
            nowMs = 8_000L,
        )
        assertEquals(
            SessionOpenStatus.Opened(
                agentIdentity = "default:cachyos-codex-koine",
                agentDisplayName = "prism",
                sessionName = "koine-codex-koine",
            ),
            openedByAgent,
        )
    }

    @Test
    fun evaluatePendingOpenDetectsLauncherErrorDisconnectAndTimeout() {
        val pending = PendingSessionOpen(
            commandMessageId = "cmd-2",
            launcherId = sampleLauncher.id,
            host = "cachyos",
            client = "codex",
            project = "/workspace/rust/koine",
            startedAtMs = 1_000L,
            baselineSessionNames = emptySet(),
            baselineOnlineAgentIds = emptySet(),
        )

        // Error reply from launcher
        val errReply = ChatMessage(
            id = "rep-1",
            direction = "received",
            inReplyTo = "cmd-2",
            text = "codex is already open in koine-codex-koine",
        )
        assertEquals(
            SessionOpenStatus.LauncherError("codex is already open in koine-codex-koine"),
            LaunchLogic.evaluatePendingOpen(
                pending = pending,
                launchers = listOf(sampleLauncher),
                cards = emptyMap(),
                replyMessage = errReply,
                nowMs = 2_000L,
            ),
        )

        // Success reply from launcher is NOT treated as an error
        assertFalse(LaunchLogic.isLauncherErrorReply("Opened codex in /workspace/rust/koine"))

        // Launcher disconnects mid-way
        assertEquals(
            SessionOpenStatus.LauncherDisconnected,
            LaunchLogic.evaluatePendingOpen(
                pending = pending,
                launchers = emptyList(),
                cards = emptyMap(),
                replyMessage = null,
                nowMs = 3_000L,
            ),
        )

        // Timeout
        assertEquals(
            SessionOpenStatus.TimedOut,
            LaunchLogic.evaluatePendingOpen(
                pending = pending,
                launchers = listOf(sampleLauncher),
                cards = emptyMap(),
                replyMessage = null,
                nowMs = 1_000L + LaunchLogic.OPEN_TIMEOUT_MS,
            ),
        )
    }

    @Test
    fun reconcileSelectedLauncherKeepsCurrentOrPicksFirstSorted() {
        val l1 = LauncherInfo(id = "default:l1", host = "zeta")
        val l2 = LauncherInfo(id = "default:l2", host = "alpha")
        assertEquals("default:l2", LaunchLogic.reconcileSelectedLauncher(null, listOf(l1, l2), emptyMap()))
        assertEquals("default:l1", LaunchLogic.reconcileSelectedLauncher("default:l1", listOf(l1, l2), emptyMap()))
        assertNull(LaunchLogic.reconcileSelectedLauncher("default:l1", emptyList(), emptyMap()))
    }
}
