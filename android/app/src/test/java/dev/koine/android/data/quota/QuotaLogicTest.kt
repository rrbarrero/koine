package dev.koine.android.data.quota

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentQuota
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.model.QuotaWindow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

class QuotaLogicTest {

    private val nowMs = Instant.parse("2026-12-28T10:00:00Z").toEpochMilli()

    @Test
    fun `quotaState returns null when quota or windows missing`() {
        val noQuota = AgentCard(id = "a1", online = true)
        assertNull(QuotaLogic.quotaState(noQuota, nowMs))

        val emptyWindows = AgentCard(
            id = "a1",
            online = true,
            quota = AgentQuota(source = "claude", measuredAt = "2026-12-28T09:58:00Z", windows = emptyList()),
        )
        assertNull(QuotaLogic.quotaState(emptyWindows, nowMs))
    }

    @Test
    fun `quotaState marks stale after 15m and veryOld after 24h offline`() {
        val freshCard = AgentCard(
            id = "a1",
            online = true,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T09:50:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.75)),
            ),
        )
        val fresh = QuotaLogic.quotaState(freshCard, nowMs)!!
        assertFalse(fresh.stale)
        assertFalse(fresh.offline)
        assertFalse(fresh.veryOld)

        val staleOnline = freshCard.copy(
            quota = freshCard.quota!!.copy(measuredAt = "2026-12-28T09:44:00Z"),
        )
        val staleInfo = QuotaLogic.quotaState(staleOnline, nowMs)!!
        assertTrue(staleInfo.stale)
        assertFalse(staleInfo.offline)
        assertFalse(staleInfo.veryOld)

        val offlineOld = freshCard.copy(
            online = false,
            quota = freshCard.quota!!.copy(measuredAt = "2026-12-27T09:00:00Z"),
        )
        val oldInfo = QuotaLogic.quotaState(offlineOld, nowMs)!!
        assertTrue(oldInfo.offline)
        assertTrue(oldInfo.stale)
        assertTrue(oldInfo.veryOld)
    }

    @Test
    fun `quotaWindowView applies web panel thresholds and resetPassed rules`() {
        val low = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "5h", remaining = 0.19, resetsAt = "2026-12-28T12:00:00Z"),
            stale = false,
            nowMs = nowMs,
        )
        assertEquals(19, low.pct)
        assertEquals(QuotaTone.Low, low.tone)
        assertEquals(QuotaResetKind.Countdown, low.resetKind)
        assertFalse(low.resetPassed)

        val warn = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "5h", remaining = 0.50, resetsAt = "2026-12-28T12:00:00Z"),
            stale = false,
            nowMs = nowMs,
        )
        assertEquals(50, warn.pct)
        assertEquals(QuotaTone.Warn, warn.tone)

        val ok = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "5h", remaining = 0.51, resetsAt = "2026-12-28T12:00:00Z"),
            stale = false,
            nowMs = nowMs,
        )
        assertEquals(QuotaTone.Ok, ok.tone)

        val expired = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "5h", remaining = 0.10, resetsAt = "2026-12-28T09:30:00Z"),
            stale = false,
            nowMs = nowMs,
        )
        assertTrue(expired.resetPassed)
        assertEquals(QuotaTone.Stale, expired.tone)
        assertEquals(QuotaResetKind.Expired, expired.resetKind)

        val otherModel = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "opus_7d", remaining = 0.05, otherModel = true),
            stale = false,
            nowMs = nowMs,
        )
        assertTrue(otherModel.otherModel)
        assertEquals(QuotaTone.Stale, otherModel.tone)

        val disabled = QuotaLogic.quotaWindowView(
            QuotaWindow(id = "extra", remaining = 0.0, disabled = true),
            stale = false,
            nowMs = nowMs,
        )
        assertTrue(disabled.disabled)
        assertEquals(QuotaTone.Disabled, disabled.tone)
        assertEquals(QuotaResetKind.Disabled, disabled.resetKind)
    }

    @Test
    fun `tightestQuota ignores disabled and otherModel windows`() {
        val card = AgentCard(
            id = "a1",
            online = true,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T09:59:00Z",
                windows = listOf(
                    QuotaWindow(id = "disabled_win", remaining = 0.0, disabled = true),
                    QuotaWindow(id = "other_win", remaining = 0.02, otherModel = true),
                    QuotaWindow(id = "5h", label = "5h", remaining = 0.42),
                    QuotaWindow(id = "7d", label = "7d", remaining = 0.85),
                ),
            ),
        )
        val info = QuotaLogic.quotaState(card, nowMs)!!
        val tightest = QuotaLogic.tightestQuota(info, nowMs)
        assertEquals("5h", tightest.tightWindow.id)
        assertEquals(42, tightest.tightView.pct)
    }

    @Test
    fun `splitQuotaWindow and groupQuotaWindows mirror app js`() {
        val w1 = QuotaWindow(id = "opus_5h", label = "Opus 5h", remaining = 0.5)
        val w2 = QuotaWindow(id = "opus_7d", label = "Opus 7d", remaining = 0.8)
        val w3 = QuotaWindow(id = "3p_weekly", remaining = 0.9)

        assertEquals(SplitQuotaWindow("Opus", "5h"), QuotaLogic.splitQuotaWindow(w1))
        assertEquals(SplitQuotaWindow("3P", "7d"), QuotaLogic.splitQuotaWindow(w3))

        val grouped = QuotaLogic.groupQuotaWindows(listOf(w1, w2, w3))
        assertEquals(2, grouped.size)
        assertEquals("Opus", grouped[0].name)
        assertEquals(2, grouped[0].items.size)
        assertEquals("3P", grouped[1].name)
        assertEquals(1, grouped[1].items.size)
    }

    @Test
    fun `buildQuotaOverviewEntries sorts ascending by tightest pct and excludes operator`() {
        val cardLow = AgentCard(
            id = "claude-low",
            kind = "claude",
            online = true,
            quota = AgentQuota(
                source = "claude",
                plan = "Max",
                measuredAt = "2026-12-28T09:59:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.12)),
            ),
            quotaPause = QuotaPause(since = "2026-12-28T09:55:00Z", until = "2026-12-28T11:00:00Z", windows = listOf("5h")),
        )
        val cardHigh = AgentCard(
            id = "codex-high",
            kind = "codex",
            online = true,
            quota = AgentQuota(
                source = "codex",
                measuredAt = "2026-12-28T09:59:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.88)),
            ),
        )
        val operatorCard = AgentCard(
            id = "operator",
            kind = "operator",
            online = true,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T09:59:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.01)),
            ),
        )
        val admin = AdminAgentRecord(
            id = "default:claude-low",
            agentId = "claude-low",
            quotaOverrideUntil = "2026-12-28T10:30:00Z",
        )

        val entries = QuotaLogic.buildQuotaOverviewEntries(
            cards = listOf(cardHigh, cardLow, operatorCard).associateBy { it.identity },
            adminAgents = listOf(admin),
            hostLabels = emptyMap(),
            unassignedLabel = "Other",
            nowMs = nowMs,
        )

        assertEquals(2, entries.size)
        assertEquals("default:claude-low", entries[0].identity)
        assertEquals(12, entries[0].tightest.tightView.pct)
        assertNotNull(entries[0].pause)
        assertEquals("2026-12-28T10:30:00Z", entries[0].overrideUntil)
        assertEquals("default:codex-high", entries[1].identity)
    }

    @Test
    fun `buildQuotaOverviewEntries orders fresh before stale or offline and excludes veryOld`() {
        val activeAt15 = AgentCard(
            id = "active-15",
            kind = "claude",
            online = true,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T09:58:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.15)),
            ),
        )
        val activeAt40 = AgentCard(
            id = "active-40",
            kind = "codex",
            online = true,
            quota = AgentQuota(
                source = "codex",
                measuredAt = "2026-12-28T09:58:00Z",
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.40)),
            ),
        )
        val offlineRecentAt5 = AgentCard(
            id = "offline-5",
            kind = "claude",
            online = false,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T08:00:00Z", // 2h ago -> stale, not veryOld
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.05)),
            ),
        )
        val staleOnlineAt2 = AgentCard(
            id = "stale-2",
            kind = "claude",
            online = true,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-28T09:30:00Z", // 30m ago -> stale
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.02)),
            ),
        )
        val veryOldOfflineAt1 = AgentCard(
            id = "ancient-1",
            kind = "claude",
            online = false,
            quota = AgentQuota(
                source = "claude",
                measuredAt = "2026-12-26T08:00:00Z", // >24h offline -> veryOld, must be excluded
                windows = listOf(QuotaWindow(id = "5h", remaining = 0.01)),
            ),
        )

        val entries = QuotaLogic.buildQuotaOverviewEntries(
            cards = listOf(veryOldOfflineAt1, offlineRecentAt5, staleOnlineAt2, activeAt40, activeAt15)
                .associateBy { it.identity },
            adminAgents = emptyList(),
            hostLabels = emptyMap(),
            unassignedLabel = "Other",
            nowMs = nowMs,
        )

        assertEquals(
            listOf(
                "default:active-15",
                "default:active-40",
                "default:stale-2",
                "default:offline-5",
            ),
            entries.map { it.identity },
        )
    }

    @Test
    fun `deserializes AgentCard quota and quota_pause and AdminAgentRecord override`() {
        val cardJson = """
            {
              "id": "mac-claude",
              "namespace": "default",
              "kind": "claude",
              "host": "macbook",
              "online": true,
              "since": "2026-12-28T08:00:00Z",
              "quota": {
                "source": "claude",
                "plan": "Pro",
                "measured_at": "2026-12-28T09:59:00Z",
                "windows": [
                  {"id": "5h", "label": "5h", "remaining": 0.15, "resets_at": "2026-12-28T11:00:00Z", "window_secs": 18000, "disabled": false, "other_model": false}
                ]
              },
              "quota_pause": {
                "since": "2026-12-28T09:55:00Z",
                "until": "2026-12-28T11:00:00Z",
                "windows": ["5h"]
              }
            }
        """.trimIndent()
        val card = KoineJson.decodeFromString<AgentCard>(cardJson)
        assertEquals("Pro", card.quota?.plan)
        assertEquals(1, card.quota?.windows?.size)
        assertEquals(0.15, card.quota!!.windows[0].remaining, 0.0001)
        assertEquals(listOf("5h"), card.quotaPause?.windows)

        val adminJson = """
            {
              "id": "default:mac-claude",
              "namespace": "default",
              "agent_id": "mac-claude",
              "enabled": true,
              "quota_override_until": "2026-12-28T12:00:00Z"
            }
        """.trimIndent()
        val admin = KoineJson.decodeFromString<AdminAgentRecord>(adminJson)
        assertEquals("2026-12-28T12:00:00Z", admin.quotaOverrideUntil)
    }
}
