package dev.koine.android.data.waiting

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.model.WaitingListResponse
import dev.koine.android.data.model.WaitingSession
import dev.koine.android.data.settings.OfflineVisibilityLogic
import java.time.Instant
import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WaitingLogicTest {

    @Test
    fun waitsForAgentFiltersByIdentity() {
        val alerts = listOf(
            WaitingAlert(agent = "team:m-ann", id = "w1", kind = "unread", count = 2),
            WaitingAlert(agent = "team:m-bob", id = "w2", kind = "terminal", tool = "bash"),
            WaitingAlert(agent = "team:m-ann", id = "w3", kind = "other"),
        )
        assertEquals(listOf("w1", "w3"), WaitingLogic.waitsForAgent(alerts, "team:m-ann").map { it.id })
        assertTrue(WaitingLogic.waitsForAgent(alerts, "team:m-cid").isEmpty())
    }

    @Test
    fun watchCapabilityDetectsUnreadUndeliveredTerminalAndOlderBridge() {
        assertEquals(
            WatchCapability.Unread,
            WaitingLogic.watchCapability(AgentCard(id = "m-ann", watches = listOf("unread"))),
        )
        assertEquals(
            WatchCapability.Undelivered,
            WaitingLogic.watchCapability(AgentCard(id = "m-bob", watches = listOf("undelivered"))),
        )
        assertEquals(
            WatchCapability.Terminal,
            WaitingLogic.watchCapability(AgentCard(id = "m-ter", watches = listOf("terminal"))),
        )
        assertEquals(
            WatchCapability.OlderBridge,
            WaitingLogic.watchCapability(AgentCard(id = "m-cid", watches = emptyList())),
        )
        assertEquals(
            WatchCapability.OlderBridge,
            WaitingLogic.watchCapability(null),
        )
    }

    @Test
    fun activeWaitingAlertsExcludesQuietEntries() {
        val alerts = listOf(
            WaitingAlert(agent = "team:m-ann", id = "w1", kind = "unread", quiet = false),
            WaitingAlert(agent = "team:m-bob", id = "w2", kind = "terminal", quiet = true),
        )
        assertEquals(listOf("w1"), WaitingLogic.activeWaitingAlerts(alerts).map { it.id })
    }

    @Test
    fun formatSinceUsesTimeOnlySameDayAndDateTimeOtherwise() {
        val nowMs = Instant.parse("2026-12-30T15:00:00Z").toEpochMilli()
        assertEquals(
            "09:30",
            WaitingLogic.formatSince("2026-12-30T09:30:00Z", nowMs = nowMs, zoneId = ZoneOffset.UTC),
        )
        assertEquals(
            "2026-12-29 22:15",
            WaitingLogic.formatSince("2026-12-29T22:15:00Z", nowMs = nowMs, zoneId = ZoneOffset.UTC),
        )
    }

    @Test
    fun resolveMachineLabelPrefersHostLabelOverRawHost() {
        val cards = mapOf(
            "team:m-ann" to AgentCard(id = "m-ann", namespace = "team", host = "box-1"),
            "team:m-bob" to AgentCard(id = "m-bob", namespace = "team", host = "box-2"),
            "team:m-cid" to AgentCard(id = "m-cid", namespace = "team", host = ""),
        )
        val labels = mapOf("box-1" to "Workstation")
        assertEquals("Workstation", WaitingLogic.resolveMachineLabel("team:m-ann", cards, labels))
        assertEquals("box-2", WaitingLogic.resolveMachineLabel("team:m-bob", cards, labels))
        assertNull(WaitingLogic.resolveMachineLabel("team:m-cid", cards, labels))
    }

    @Test
    fun offlineVisibilityStillShowsOfflineAgentWithWaitingAlert() {
        assertFalse(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
                hasWaitingAlert = false,
            ),
        )
        assertTrue(
            OfflineVisibilityLogic.shouldShowAgent(
                online = false,
                pendingApprovalsCount = 0,
                showOfflineAgents = false,
                hasSearchQuery = false,
                hasWaitingAlert = true,
            ),
        )
    }

    @Test
    fun hiddenAlertsAreNotMarkedAndOldServersSendNeitherFieldNorSession() {
        val json = """{"waiting":[
            {"agent":"team:m-ann","id":"w1","kind":"stopped","since":"2027-01-01T09:00:00Z","tool":null,"command":null,
             "session":{"launcher":"team:l-box","name":"claude-app","host":"box-1"}},
            {"agent":"team:m-bob","id":"w2","kind":"unread","count":2,"hidden":true},
            {"agent":"team:m-bob","id":"w3","kind":"unread","count":2}]}"""
        val waiting = KoineJson.decodeFromString<WaitingListResponse>(json).waiting
        assertEquals(listOf("w1", "w3"), WaitingLogic.activeWaitingAlerts(waiting).map { it.id })
        assertEquals("claude-app", waiting[0].session?.name)
        assertNull(waiting[2].session)
    }

    @Test
    fun theTerminalOfAStoppedOneIsItsOwnSessionIfStillOpenAndShown() {
        val alert = WaitingAlert(
            agent = "team:m-ann",
            id = "w1",
            kind = "stopped",
            session = WaitingSession(launcher = "team:l-box", name = "claude-app", host = "box-1"),
        )
        fun of(terminal: String?, vararg names: String) = WaitingLogic.terminalOf(
            alert,
            cards = emptyMap(),
            adminAgents = emptyList(),
            launchers = listOf(LauncherInfo(id = "team:l-box", terminal = terminal, sessions = names.map { LauncherSession(it) })),
        )
        assertEquals("team:l-box" to "claude-app", of("view", "other", "claude-app"))
        assertNull("its launcher does not show terminals", of(null, "claude-app"))
        assertNull("it was closed", of("control", "other"))
        assertEquals("box-1", WaitingLogic.resolveMachineLabel("team:m-ann", emptyMap(), emptyMap(), alert.session?.host))
    }
}
