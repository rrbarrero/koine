package dev.koine.android.data.record

import dev.koine.android.data.model.AgentCard
import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class FixAsked(val to: String = "", val at: String = "")

/** A request to confirm, as koined keeps it. Never written to the device. */
@Serializable
data class RecordedRequest(
    val id: String,
    val agent: String,
    val at: String = "",
    val client: String = "",
    val host: String = "",
    val cwd: String = "",
    val tool: String = "",
    val command: String = "",
    val why: String = "",
    val forms: List<String> = emptyList(),
    val outcome: String = "",
    val cut: Boolean = false,
    val reason: String? = null,
    val asked: FixAsked? = null,
)

/** One of the times it was asked. */
@Serializable
data class RequestTime(
    val id: String,
    val at: String = "",
    val outcome: String = "",
    @SerialName("ended_at") val endedAt: String? = null,
    @SerialName("not_run") val notRun: Boolean = false,
    val left: String? = null,
    val cwd: String = "",
    val host: String = "",
    val asked: FixAsked? = null,
    val reason: String? = null,
    val cleared: Boolean = false,
)

/** The same command of the same agent, with every time it was asked, newest first. */
@Serializable
data class RecordRow(
    val first: RecordedRequest,
    val times: List<RequestTime> = emptyList(),
    @SerialName("again_since_cleared") val againSinceCleared: String? = null,
) {
    val waiting: Boolean get() = first.outcome == "waiting"
    val cleared: Boolean get() = times.isNotEmpty() && times.all { it.cleared }
    val asked: FixAsked? get() = times.mapNotNull { it.asked }.maxByOrNull { it.at }
}

@Serializable
data class LastClear(val id: String = "", val at: String = "")

@Serializable
data class RequestRecord(
    /** `off`: koined keeps none. */
    val keep: String = "",
    val total: Int = 0,
    val rows: List<RecordRow> = emptyList(),
    @SerialName("more_rows") val moreRows: Int = 0,
    @SerialName("more_requests") val moreRequests: Int = 0,
    /** With [now], what the list held when it was read: clearing hides no more than that. */
    val mark: Long = 0,
    val now: String = "",
    @SerialName("last_clear") val lastClear: LastClear? = null,
)

@Serializable
data class ClearRequest(
    val mark: Long,
    val painted: String,
    val agent: String? = null,
    val search: String? = null,
    val tool: String? = null,
    val command: String? = null,
    val request: String? = null,
)

@Serializable
data class ClearResponse(val id: String)

@Serializable
data class RecordReader(val agent: String, val since: String = "")

@Serializable
data class RecordReaders(val readers: List<RecordReader> = emptyList())

@Serializable
data class LogFile(val name: String, val text: String)

@Serializable
data class FixRequest(val to: String, val text: String, val ids: List<String> = emptyList(), val file: LogFile? = null)

enum class RecordPeriod(val days: Int, val cleared: Boolean = false) {
    Today(1), Week(7), Month(30), Cleared(30, cleared = true)
}

data class RecordFilter(
    val period: RecordPeriod = RecordPeriod.Today,
    val agent: String? = null,
    val search: String = "",
)

object RecordLogic {

    /** koined takes no more in one send. */
    const val MAX_IDS = 20_000
    private const val LINE = 200

    /** What still waits goes first, whatever the order. */
    fun sorted(rows: List<RecordRow>, repeatedFirst: Boolean): List<RecordRow> {
        val newest = compareByDescending<RecordRow> { it.first.at }
        val order = if (repeatedFirst) compareByDescending<RecordRow> { it.times.size }.then(newest) else newest
        return rows.sortedWith(compareBy<RecordRow> { !it.waiting }.then(order))
    }

    /** A command in one line; a long one is not read whole only to be cut. */
    fun oneLine(request: RecordedRequest): String =
        request.command.ifBlank { request.tool }.take(LINE).replace(Regex("\\s+"), " ").trim()

    fun clearAll(record: RequestRecord, filter: RecordFilter) = ClearRequest(
        mark = record.mark, painted = record.now, agent = filter.agent, search = filter.search.trim().ifEmpty { null },
    )

    fun clearRow(record: RequestRecord, row: RecordRow): ClearRequest {
        val c = row.first
        val base = ClearRequest(mark = record.mark, painted = record.now, agent = c.agent)
        return if (c.command.isEmpty()) base.copy(request = c.id) else base.copy(tool = c.tool, command = c.command)
    }

    fun hasOver(record: RequestRecord): Boolean =
        record.rows.any { row -> row.times.any { it.outcome != "waiting" && !it.cleared } }

    /** Who to ask: first those that asked, the most repeated before, then the others. */
    fun candidates(rows: List<RecordRow>, cards: Map<String, AgentCard>, name: (String) -> String): List<String> {
        val asked = rows.groupBy { it.first.agent }.entries
            .sortedByDescending { (_, r) -> r.sumOf { it.times.size } }.map { it.key }
        val others = cards.values.filter { it.kind != "operator" && it.kind != "launcher" && it.identity !in asked }
            .map { it.identity }.sortedBy { name(it).lowercase() }
        return asked + others
    }

    fun counted(n: Int, one: String, many: String) = if (n == 1) "1 $one" else "$n $many"

    private fun size(rows: List<RecordRow>) =
        "${counted(rows.sumOf { it.times.size }, "request", "requests")}, " +
            counted(rows.size, "distinct command", "distinct commands")

    /** What the agent is asked, for a whole list or for one command. In English, as the panel does. */
    fun message(rows: List<RecordRow>, one: Boolean): String {
        val wish = "If it takes a rule, give me the exact line and what it allows; do not add it yourself."
        return if (one) {
            val c = rows.first().first
            val times = rows.first().times.size
            "This request to confirm keeps coming to me (${counted(times, "time", "times")}): " +
                "${oneLine(c)}\n\nIt is whole in the attached file, with every time it was asked: read it with fetch_attachment.\n\n" +
                "Find a way of doing this that does not ask each time: another way of writing it, a fixed script, or a rule. $wish"
        } else {
            "The attached file is the log of the requests to confirm I got: ${size(rows)}, the most repeated first. " +
                "Read it with fetch_attachment.\n\n" +
                "For each distinct command, propose a way of doing it that does not ask each time: another way of writing it, " +
                "a fixed script, or a rule. $wish Start with the most repeated."
        }
    }

    /**
     * The log an agent gets. Each command goes once, whole, with every time it was asked under it:
     * a long list stays small enough to send.
     */
    fun log(rows: List<RecordRow>, record: RequestRecord, name: (String) -> String, now: Instant = Instant.now()): String {
        val out = StringBuilder()
        out.append("# Requests to confirm\n\n")
        out.append("Exported ${utc(now.toString())} UTC from the koine app. ${size(rows)}. Times are UTC.\n\n")
        if (record.moreRows > 0) {
            out.append(
                "Left out: ${counted(record.moreRows, "distinct command", "distinct commands")} " +
                    "(${counted(record.moreRequests, "request", "requests")}) asked less recently.\n\n",
            )
        }
        out.append("Each command is exactly as koine kept it, between the fences. [hidden] marks a part that looked like a secret.\n")
        sorted(rows, repeatedFirst = true).forEachIndexed { i, row ->
            val c = row.first
            val text = c.command.ifBlank { c.tool }
            val fence = fence(text)
            out.append("\n## ${i + 1}. ${counted(row.times.size, "time", "times")}: ${name(c.agent)}\n\n")
            out.append("${fence}text\n$text\n$fence\n")
            if (c.cut) out.append("Note: not whole, only its beginning was kept.\n")
            out.append("- Agent: ${name(c.agent)} (${c.agent})\n")
            out.append("- Machine: ${c.host.ifBlank { "not known" }}\n- Folder: ${c.cwd.ifBlank { "not known" }}\n")
            out.append("- Client: ${c.client.ifBlank { "not known" }}\n- Tool: ${c.tool}\n")
            out.append("- Why it asked: ${c.why.ifBlank { "not known" }.replace('_', ' ')}\n")
            if (c.forms.isNotEmpty()) out.append("- How it is written: ${c.forms.joinToString { it.replace('_', ' ') }}\n")
            row.asked?.let { out.append("- Already asked to fix: ${name(it.to)} at ${utc(it.at)}\n") }
            out.append("- Times:\n")
            for (t in row.times) {
                out.append("  - ${utc(t.at)}: ${outcome(t)}")
                if (t.cwd.isNotBlank() && t.cwd != c.cwd) out.append(", in ${t.cwd}")
                if (t.host.isNotBlank() && t.host != c.host) out.append(", on ${t.host}")
                t.reason?.let { out.append(", saying: \"${it.replace('\n', ' ')}\"") }
                out.append('\n')
            }
        }
        return out.toString()
    }

    private fun outcome(t: RequestTime) = when (t.outcome) {
        "approved" -> "approved by the operator"
        "denied" -> "denied by the operator"
        "expired" -> if (t.notRun) "nobody answered in time, so it did not run" else "nobody answered in time"
        "waiting" -> "still waiting for the operator"
        "in_client" -> if (t.left == "by_choice") "its client decided, as the operator chose" else "its client decided it without the operator"
        else -> "not known"
    }

    /** A fence no line of [text] can close. */
    fun fence(text: String): String =
        "`".repeat(maxOf(3, (Regex("`+").findAll(text).maxOfOrNull { it.value.length } ?: 0) + 1))

    private val MINUTE = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm").withZone(ZoneOffset.UTC)
    private fun utc(iso: String) = runCatching { MINUTE.format(Instant.parse(iso)) }.getOrDefault(iso)
}
