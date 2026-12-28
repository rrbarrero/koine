package dev.koine.android.ui.chats

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performTouchInput
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import java.time.Instant

/**
 * Verifies on a real emulator:
 * 1. Scrolled down to Agent 08, Agent 08 moves to top -> anchored to Agent 09, does NOT jump to top.
 * 2. At top, Agent 12 moves to top -> Agent 12 immediately visible at top.
 * 3. Scrolled down to Agent 08, a LOWER chat (Agent 15) moves to top -> Agent 08 stays at same Y
 *    position (does NOT shift everything down a row).
 * 4. User drags/scrolls while reorders happen -> scroll anchor updates cleanly and does NOT jump
 *    back to an old frozen position on subsequent reorders.
 */
class ChatsScrollStabilityTest {

    @get:Rule
    val composeRule = createComposeRule()

    private val base = Instant.parse("2026-12-28T10:00:00Z")

    private fun buildCards(count: Int): Map<String, AgentCard> {
        return (1..count).associate { i ->
            val id = "agent-${i.toString().padStart(2, '0')}"
            "default:$id" to AgentCard(
                id = id,
                namespace = "default",
                kind = "claude",
                host = "box",
                alias = "Agent ${i.toString().padStart(2, '0')}",
                online = true,
            )
        }
    }

    private fun buildSummaries(count: Int): List<AgentConversationSummary> {
        return (1..count).map { i ->
            val id = "agent-${i.toString().padStart(2, '0')}"
            AgentConversationSummary(
                peer = "default:$id",
                lastAt = base.minusSeconds(i * 60L).toString(),
                lastText = "Message $i",
                lastDirection = "received",
            )
        }
    }

    @Test
    fun scrolledDownDoesNotJumpWhenFirstVisibleChatMovesToTop() {
        val cards = buildCards(20)
        var summaries by mutableStateOf(buildSummaries(20))

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Agent 08").assertIsDisplayed()

        summaries = summaries.map { s ->
            if (s.peer == "default:agent-08") {
                s.copy(lastAt = base.plusSeconds(60).toString(), lastText = "Brand new!")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Anchored to Agent 09 (next visible) instead of jumping to Agent 01
        composeRule.onNodeWithText("Agent 09").assertIsDisplayed()
        val agent01Nodes = composeRule.onAllNodes(hasText("Agent 01")).fetchSemanticsNodes()
        assertTrue("Expected list to stay scrolled down instead of jumping to Agent 01", agent01Nodes.isEmpty())
    }

    @Test
    fun atTopShowsNewlyBumpedChatImmediately() {
        val cards = buildCards(15)
        var summaries by mutableStateOf(buildSummaries(15))

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithText("Agent 01").assertIsDisplayed()

        summaries = summaries.map { s ->
            if (s.peer == "default:agent-12") {
                s.copy(lastAt = base.plusSeconds(120).toString(), lastText = "Now first!")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        composeRule.onNodeWithText("Agent 12").assertIsDisplayed()
        composeRule.onNodeWithText("Now first!").assertIsDisplayed()
    }

    @Test
    fun scrolledDownDoesNotShiftRowsWhenLowerChatMovesToTop() {
        val cards = buildCards(20)
        var summaries by mutableStateOf(buildSummaries(20))

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()
        val boundsBefore = composeRule.onNodeWithText("Agent 08").getUnclippedBoundsInRoot()

        // Agent 15 (below Agent 08) receives a new message and moves above Agent 08
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-15") {
                s.copy(lastAt = base.plusSeconds(90).toString(), lastText = "Moved from below")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Agent 08 must remain at the EXACT same vertical position (not pushed down by 1 row!)
        val boundsAfter = composeRule.onNodeWithText("Agent 08").getUnclippedBoundsInRoot()
        assertEquals(
            "Agent 08 should stay anchored at same top Y when a lower chat moves up",
            boundsBefore.top.value,
            boundsAfter.top.value,
            2.0f,
        )
    }

    @Test
    fun resolvedApprovalAboveDoesNotJumpFirstVisibleChat() {
        val cards = buildCards(20)
        val summaries = buildSummaries(20)
        var approvals by mutableStateOf(
            listOf(
                ApprovalItem(
                    id = "apr-1",
                    agent = "default:agent-01",
                    tool = "Bash",
                    summary = "cargo test",
                    expiresAt = base.plusSeconds(300).toString(),
                ),
            ),
        )

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    approvals = approvals,
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        // Scroll down so Agent 08 is at top of viewport
        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(11)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Agent 08").assertIsDisplayed()

        // Approval above resolves and disappears -> Agent 08 did NOT overtake anything, must stay visible!
        approvals = emptyList()
        composeRule.waitForIdle()

        composeRule.onNodeWithText("Agent 08").assertIsDisplayed()
    }

    @Test
    fun bothFirstAndSecondVisibleOvertakingAnchorsToThird() {
        val cards = buildCards(20)
        var summaries by mutableStateOf(buildSummaries(20))

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Agent 08").assertIsDisplayed()

        // Both Agent 08 (first visible) and Agent 09 (second visible) receive messages simultaneously
        summaries = summaries.map { s ->
            when (s.peer) {
                "default:agent-08" -> s.copy(lastAt = base.plusSeconds(60).toString(), lastText = "Bump 8")
                "default:agent-09" -> s.copy(lastAt = base.plusSeconds(61).toString(), lastText = "Bump 9")
                else -> s
            }
        }
        composeRule.waitForIdle()

        // Must anchor to Agent 10 (not follow Agent 08 or Agent 09 to the top!)
        composeRule.onNodeWithText("Agent 10").assertIsDisplayed()
        val agent01Nodes = composeRule.onAllNodes(hasText("Agent 01")).fetchSemanticsNodes()
        assertTrue("Expected list not to jump to top when both first and second visible moved up", agent01Nodes.isEmpty())
    }

    @Test
    fun reorderDuringActiveDragDoesNotFreezeOrJumpBack() {
        val cards = buildCards(25)
        var summaries by mutableStateOf(buildSummaries(25))

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ChatsListScreen(
                    agentSummaries = summaries,
                    groupSummaries = emptyList(),
                    groups = emptyList(),
                    cards = cards,
                    hostLabels = emptyMap(),
                    isLoading = false,
                    onRefresh = {},
                    onOpenChat = {},
                    nowMsOverride = base.toEpochMilli(),
                )
            }
        }

        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()

        // Begin an active finger drag and hold finger down while reorder happens mid-drag!
        composeRule.onNodeWithTag("chats_lazy_column").performTouchInput {
            down(center)
            moveBy(Offset(0f, -260f))
        }
        // Trigger reorder WHILE the drag gesture is still in progress
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-08") {
                s.copy(lastAt = base.plusSeconds(60).toString(), lastText = "Mid-drag bump")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Continue dragging and release
        composeRule.onNodeWithTag("chats_lazy_column").performTouchInput {
            moveBy(Offset(0f, -260f))
            up()
        }
        composeRule.waitForIdle()

        // Trigger another reorder afterwards -> must NOT jump back to Agent 01
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-24") {
                s.copy(lastAt = base.plusSeconds(120).toString(), lastText = "Second bump")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        val agent01Nodes = composeRule.onAllNodes(hasText("Agent 01")).fetchSemanticsNodes()
        assertTrue("Expected list not to jump back to top after mid-drag reorder", agent01Nodes.isEmpty())
    }
}
