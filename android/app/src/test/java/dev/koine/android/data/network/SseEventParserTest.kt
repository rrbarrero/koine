package dev.koine.android.data.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SseEventParserTest {

    @Test
    fun parsesApprovalsIgnoringUnknownFields() {
        val json = """
            [
              {
                "id": "apr-1",
                "agent": "default:cachyos-codex",
                "conversation": "conv-42",
                "tool": "Bash",
                "summary": "cargo test --locked",
                "truncated": false,
                "cwd": "/workspace/project",
                "expires_at": "2026-12-27T20:00:00Z",
                "future_field": {"nested": true}
              }
            ]
        """.trimIndent()

        val event = SseEventParser.parse("approvals", json)
        assertTrue(event is SseEvent.Approvals)
        val items = (event as SseEvent.Approvals).items
        assertEquals(1, items.size)
        assertEquals("apr-1", items[0].id)
        assertEquals("default:cachyos-codex", items[0].agent)
        assertEquals("cargo test --locked", items[0].summary)
        assertEquals("/workspace/project", items[0].cwd)
    }

    @Test
    fun parsesSnapshotCardRemovedAndHostLabels() {
        val snapshot = SseEventParser.parse(
            "snapshot",
            """[{"id":"agent-1","namespace":"default","kind":"codex","host":"srv1","cwd":"/app","description":"","online":true,"since":"2026-12-27T10:00:00Z","alias":"bloom","unknown":123}]""",
        ) as SseEvent.Snapshot
        assertEquals(1, snapshot.cards.size)
        assertEquals("default:agent-1", snapshot.cards[0].identity)
        assertEquals("bloom", snapshot.cards[0].displayName)

        val removed = SseEventParser.parse("removed", """{"id":"default:agent-1"}""") as SseEvent.CardRemoved
        assertEquals("default:agent-1", removed.id)

        val labels = SseEventParser.parse(
            "host_labels",
            """[{"host":"srv1","label":"Workstation","updated_at":"2026-12-27T10:00:00Z"}]""",
        ) as SseEvent.HostLabels
        assertEquals("Workstation", labels.labels.single().label)
    }

    @Test
    fun ignoresTasksUnknownEventsAndMalformedPayloads() {
        assertNull(SseEventParser.parse("tasks", """[{"id":"t1"}]"""))
        assertNull(SseEventParser.parse("future_event", """{"hello":"world"}"""))
        assertNull(SseEventParser.parse("approvals", """not-json"""))
    }
}
