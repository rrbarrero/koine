package dev.koine.android.data.approvals

import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ApprovalQuestion
import java.time.Instant

/** What the operator chose so far for one question. Kept in memory only. */
data class QuestionChoice(
    val labels: Set<String> = emptySet(),
    val other: String = "",
)

/** What a request asks for: each one is worded and answered in its own way. */
enum class ApprovalKind { Command, Plan, Question }

/** Rules of the approvals of Claude Code (API.md, section 6), free of UI. */
object ApprovalLogic {
    const val PLAN_TOOL = "ExitPlanMode"

    /** koined refuses a longer answer (MAX_SUMMARY, in bytes). */
    const val MAX_ANSWER_BYTES = 4096

    fun kindOf(item: ApprovalItem): ApprovalKind = when {
        item.questions.isNotEmpty() -> ApprovalKind.Question
        item.tool == PLAN_TOOL -> ApprovalKind.Plan
        else -> ApprovalKind.Command
    }

    /** There is something to read or answer that the list does not show. */
    fun needsReview(item: ApprovalItem): Boolean =
        !item.detail.isNullOrEmpty() || item.questions.isNotEmpty()

    /** It also waits in its terminal, where it can be answered first. */
    fun waitsInTerminal(item: ApprovalItem): Boolean {
        val asked = parseMillis(item.askedAt) ?: return false
        val ring = parseMillis(item.ringAt) ?: return false
        // A subagent's prompt reaches its terminal only after this one.
        return ring > asked
    }

    /** Whole minutes since it was asked, or null if it has a countdown instead. */
    fun minutesSinceAsked(item: ApprovalItem, nowMs: Long): Long? {
        val asked = parseMillis(item.askedAt) ?: return null
        return ((nowMs - asked) / 60_000L).coerceAtLeast(0L)
    }

    /** Choosing an option: one only, unless the question takes several. */
    fun toggleOption(question: ApprovalQuestion, choice: QuestionChoice, label: String): QuestionChoice =
        if (question.multiple) {
            choice.copy(labels = if (label in choice.labels) choice.labels - label else choice.labels + label)
        } else {
            QuestionChoice(labels = setOf(label))
        }

    /** Writing another answer: with one answer only, it takes the place of the option. */
    fun writeOther(question: ApprovalQuestion, choice: QuestionChoice, text: String): QuestionChoice =
        if (!question.multiple && text.isNotBlank()) {
            QuestionChoice(other = text)
        } else {
            choice.copy(other = text)
        }

    /** The answer to each question, by its text, or null while one has none or is too long. */
    fun answers(item: ApprovalItem, choices: Map<String, QuestionChoice>): Map<String, String>? {
        val answers = LinkedHashMap<String, String>()
        for (q in item.questions) {
            val choice = choices[q.question] ?: return null
            val said = q.options.map { it.label }.filter { it in choice.labels } +
                listOf(choice.other.trim()).filter { it.isNotEmpty() }
            val answer = said.joinToString(", ")
            if (answer.isBlank() || answer.toByteArray().size > MAX_ANSWER_BYTES) return null
            answers[q.question] = answer
        }
        return answers
    }

    private fun parseMillis(iso: String?): Long? =
        iso?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }
}
