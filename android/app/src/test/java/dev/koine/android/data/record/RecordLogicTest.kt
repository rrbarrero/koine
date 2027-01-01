package dev.koine.android.data.record

import dev.koine.android.data.model.AgentCard
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Invented data. */
class RecordLogicTest {

    private fun row(id: String, command: String, times: Int, at: String = "2027-01-01T09:00:00Z", agent: String = "team:m-1", outcome: String = "approved") =
        RecordRow(
            RecordedRequest(id = id, agent = agent, at = at, client = "codex", host = "box", cwd = "~/web", tool = "Bash", command = command, outcome = outcome),
            List(times) { RequestTime(id = "$id-$it", at = at, outcome = outcome, cwd = "~/web", host = "box") },
        )

    private val record = RequestRecord(mark = 41, now = "2027-01-01T10:00:00Z")

    @Test
    fun whatWaitsGoesFirstWhateverTheOrder() {
        val rows = listOf(
            row("a", "ls", 1, "2027-01-01T09:30:00Z"),
            row("b", "make", 5, "2027-01-01T09:10:00Z"),
            row("c", "rm x", 1, "2027-01-01T08:00:00Z", outcome = "waiting"),
        )
        assertEquals(listOf("c", "a", "b"), RecordLogic.sorted(rows, false).map { it.first.id })
        assertEquals(listOf("c", "b", "a"), RecordLogic.sorted(rows, true).map { it.first.id })
    }

    @Test
    fun clearingHidesNoMoreThanTheListThatWasRead() {
        val all = RecordLogic.clearAll(record, RecordFilter(agent = "team:m-1", search = " make "))
        assertEquals(ClearRequest(41, "2027-01-01T10:00:00Z", agent = "team:m-1", search = "make"), all)
        val one = RecordLogic.clearRow(record, row("a", "ls", 2))
        assertEquals(listOf("Bash", "ls", null), listOf(one.tool, one.command, one.request))
        val bare = RecordLogic.clearRow(record, row("a", "", 1))
        assertEquals(listOf(null, null, "a"), listOf(bare.tool, bare.command, bare.request))
        assertFalse(RecordLogic.hasOver(record.copy(rows = listOf(row("c", "x", 1, outcome = "waiting")))))
        assertTrue(RecordLogic.hasOver(record.copy(rows = listOf(row("a", "x", 1)))))
    }

    @Test
    fun theLogHoldsEachCommandWholeOnceAndEveryTime() {
        val command = "cat <<EOF\n```\nhola\n```\nEOF"
        val log = RecordLogic.log(listOf(row("a", "ls", 1), row("b", command, 3)), record.copy(moreRows = 2, moreRequests = 9), { it }, Instant.parse("2027-01-01T10:00:00Z"))
        assertEquals(1, log.split(command).size - 1)
        assertTrue(log.contains("````text\n$command\n````\n"))
        assertTrue(log.indexOf("## 1. 3 times") < log.indexOf("## 2. 1 time"))
        assertEquals(4, log.split("2027-01-01 09:00: approved by the operator").size - 1)
        assertTrue(log.contains("Left out: 2 distinct commands (9 requests)"))
    }

    @Test
    fun aListAsLongAsKoinedGivesStaysFarBelowWhatOneSendTakes() {
        val rows = (1..2_000).map { row("r$it", "echo $it " + "x".repeat(500), 10) }
        val log = RecordLogic.log(rows, record, { it })
        assertTrue("${log.length}", log.length < 3_000_000)
        assertTrue(RecordLogic.message(rows, one = false).length < 1_000)
        assertTrue(RecordLogic.message(listOf(row("a", "x".repeat(50_000), 1)), one = true).length < 1_000)
    }

    @Test
    fun thoseThatAskedMostAreOfferedFirstAndNeverALauncher() {
        fun card(id: String, kind: String) = AgentCard(id = id, namespace = "team", kind = kind, online = true)
        val cards = listOf(card("m-1", "codex"), card("m-2", "claude"), card("m-3", "claude"), card("l-box", "launcher"), card("operator", "operator"))
            .associateBy { it.identity }
        val rows = listOf(row("a", "ls", 1, agent = "team:m-1"), row("b", "make", 5, agent = "team:m-3"))
        assertEquals(listOf("team:m-3", "team:m-1", "team:m-2"), RecordLogic.candidates(rows, cards) { it })
    }
}
