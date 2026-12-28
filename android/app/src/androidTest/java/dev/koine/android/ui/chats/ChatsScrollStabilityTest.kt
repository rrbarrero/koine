package dev.koine.android.ui.chats

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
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
    fun userDragFollowedByReorderDoesNotJumpBackToStalePosition() {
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

        // Scroll to Agent 08, trigger reorder of Agent 08
        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-08") {
                s.copy(lastAt = base.plusSeconds(60).toString(), lastText = "First bump")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // User drags further down to a new area
        composeRule.onNodeWithTag("chats_lazy_column").performTouchInput { swipeUp() }
        composeRule.waitForIdle()

        // Trigger another reorder (Agent 24 moves up)
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-24") {
                s.copy(lastAt = base.plusSeconds(120).toString(), lastText = "Second bump")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Must NOT have jumped back to Agent 01 or Agent 08 at top
        val agent01Nodes = composeRule.onAllNodes(hasText("Agent 01")).fetchSemanticsNodes()
        assertTrue("Expected list not to jump back to top after drag + reorder", agent01Nodes.isEmpty())
    }
}
