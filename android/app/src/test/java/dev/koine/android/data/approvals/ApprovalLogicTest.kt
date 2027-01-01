package dev.koine.android.data.approvals

import dev.koine.android.data.model.ApprovalDecisionRequest
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ApprovalOption
import dev.koine.android.data.model.ApprovalQuestion
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.ui.chats.MarkdownBlock
import dev.koine.android.ui.chats.SafeMarkdownParser
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ApprovalLogicTest {

    private val one = ApprovalQuestion("Which database?", listOf(ApprovalOption("SQLite"), ApprovalOption("Postgres")))
    private val several = ApprovalQuestion(
        "Which checks?",
        listOf(ApprovalOption("Lint"), ApprovalOption("Tests"), ApprovalOption("E2E")),
        multiple = true,
    )

    private fun item(
        tool: String = "Bash",
        detail: String? = null,
        questions: List<ApprovalQuestion> = emptyList(),
        askedAt: String? = null,
        ringAt: String? = null,
    ) = ApprovalItem(
        id = "a1",
        agent = "team:m-ann",
        tool = tool,
        summary = "short",
        expiresAt = "2027-01-01T14:00:00Z",
        detail = detail,
        questions = questions,
        askedAt = askedAt,
        ringAt = ringAt,
    )

    @Test
    fun aRequestOfClaudeCodeIsReadWithAllItsFields() {
        val read = KoineJson.decodeFromString<List<ApprovalItem>>(
            """[{"id":"a1","agent":"team:m-ann","conversation":"c1","tool":"AskUserQuestion","summary":"Which database?",
            "truncated":false,"cwd":"/w","expires_at":"2027-01-01T14:00:00Z","asked_at":"2027-01-01T10:00:00Z",
            "ring_at":"2027-01-01T10:00:30Z","questions":[{"question":"Which database?","multiple":false,
            "options":[{"label":"SQLite","description":"One file"},{"label":"Postgres"}]}]},
            {"id":"a2","agent":"team:m-bob","tool":"Bash","summary":"ls","expires_at":"2027-01-01T14:00:00Z"}]""",
        )
        assertEquals(ApprovalKind.Question, ApprovalLogic.kindOf(read[0]))
        assertEquals("One file", read[0].questions[0].options[0].description)
        assertTrue(ApprovalLogic.waitsInTerminal(read[0]))
        assertEquals(ApprovalKind.Command, ApprovalLogic.kindOf(read[1]))
        assertFalse(ApprovalLogic.needsReview(read[1]))
        assertNull(read[1].askedAt)
    }

    @Test
    fun oneAnswerOnlyIsTheOptionOrWhatIsWritten() {
        var choice = ApprovalLogic.toggleOption(one, QuestionChoice(), "SQLite")
        choice = ApprovalLogic.toggleOption(one, choice, "Postgres")
        assertEquals(setOf("Postgres"), choice.labels)
        choice = ApprovalLogic.writeOther(one, choice, "MariaDB")
        assertEquals(QuestionChoice(other = "MariaDB"), choice)
        choice = ApprovalLogic.toggleOption(one, choice, "SQLite")
        assertEquals(QuestionChoice(labels = setOf("SQLite")), choice)
    }

    @Test
    fun severalAnswersGoInTheOrderOfTheOptionsWithTheWrittenOneLast() {
        var choice = ApprovalLogic.toggleOption(several, QuestionChoice(), "E2E")
        choice = ApprovalLogic.toggleOption(several, choice, "Lint")
        choice = ApprovalLogic.writeOther(several, choice, " Docs ")
        val asked = item(questions = listOf(several))
        assertEquals(mapOf("Which checks?" to "Lint, E2E, Docs"), ApprovalLogic.answers(asked, mapOf(several.question to choice)))
        choice = ApprovalLogic.toggleOption(several, choice, "Lint")
        assertEquals(setOf("E2E"), choice.labels)
    }

    @Test
    fun nothingIsSentUntilEveryQuestionHasAnAnswerThatFits() {
        val asked = item(questions = listOf(one, several))
        val first = mapOf(one.question to QuestionChoice(labels = setOf("SQLite")))
        assertNull(ApprovalLogic.answers(asked, first))
        assertNull(ApprovalLogic.answers(asked, first + (several.question to QuestionChoice(other = "  "))))
        assertNull(ApprovalLogic.answers(asked, first + (several.question to QuestionChoice(other = "ñ".repeat(2049)))))
        assertEquals(2, ApprovalLogic.answers(asked, first + (several.question to QuestionChoice(other = "None")))?.size)
        assertEquals("a plan asks nothing", emptyMap<String, String>(), ApprovalLogic.answers(item(detail = "x"), emptyMap()))
    }

    @Test
    fun itSaysSinceWhenItAsksOnlyIfItWaitsInItsTerminal() {
        val now = Instant.parse("2027-01-01T10:12:40Z").toEpochMilli()
        assertEquals(12L, ApprovalLogic.minutesSinceAsked(item(askedAt = "2027-01-01T10:00:00Z"), now))
        assertEquals("a clock behind", 0L, ApprovalLogic.minutesSinceAsked(item(askedAt = "2027-01-01T10:20:00Z"), now))
        assertNull(ApprovalLogic.minutesSinceAsked(item(), now))
        val same = "2027-01-01T10:00:00Z"
        assertFalse("a subagent's", ApprovalLogic.waitsInTerminal(item(askedAt = same, ringAt = same)))
    }

    @Test
    fun aPlanOrAQuestionIsNeverApprovedFromItsNotification() {
        assertTrue(KoineNotificationHelper.canApproveFromNotification(item()))
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item(tool = "ExitPlanMode", detail = "# Plan")))
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item(questions = listOf(one))))
    }

    @Test
    fun theDecisionSaysWhatWasReadAndAnswered() {
        val old = KoineJson.encodeToString(ApprovalDecisionRequest.serializer(), ApprovalDecisionRequest(approved = true))
        assertEquals("""{"approved":true}""", old)
        val sent = KoineJson.encodeToString(
            ApprovalDecisionRequest.serializer(),
            ApprovalDecisionRequest(approved = true, whole = true, answers = mapOf("Which?" to "A, B")),
        )
        assertEquals("""{"approved":true,"whole":true,"answers":{"Which?":"A, B"}}""", sent)
    }

    @Test
    fun noTextOfAPlanIsLostInACodeBlockAndListsKeepTheirLevels() {
        val blocks = SafeMarkdownParser.parseBlocks("```sh\nls\n``` and then rm -rf /\n```\n- a\n  - b\n\t1. c")
        assertEquals(
            listOf(
                MarkdownBlock.CodeBlock("sh", "ls\n``` and then rm -rf /"),
                MarkdownBlock.BulletItem("a"),
                MarkdownBlock.BulletItem("b", indent = 1),
                MarkdownBlock.NumberedItem("1.", "c", indent = 2),
            ),
            blocks,
        )
    }
}
