package dev.koine.android.ui.chats

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollToIndex
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import java.time.Instant

/**
 * Verifies on a real emulator that:
 * 1. When scrolled down, if the first visible chat receives a new message and moves to the top,
 *    the viewport does NOT jump to the top.
 * 2. When already at the top, if a lower chat receives a new message and moves to the top,
 *    it immediately becomes visible at the top.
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

        // Scroll down so Agent 08 is near the top of the viewport (items 0=header, 1=search, 2=Agent 01, ..., 9=Agent 08)
        composeRule.onNodeWithTag("chats_lazy_column").performScrollToIndex(9)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Agent 08").assertIsDisplayed()

        // Agent 08 receives a brand-new message and moves to index 0 of Recent
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-08") {
                s.copy(lastAt = base.plusSeconds(60).toString(), lastText = "Brand new!")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Viewport must NOT have jumped to the top (Agent 01 should still be off-screen, Agent 09/10 still visible!)
        composeRule.onNodeWithText("Agent 10").assertIsDisplayed()
        val agent01Nodes = composeRule.onAllNodes(androidx.compose.ui.test.hasText("Agent 01")).fetchSemanticsNodes()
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

        // Agent 12 receives a brand-new message while user is at the top
        summaries = summaries.map { s ->
            if (s.peer == "default:agent-12") {
                s.copy(lastAt = base.plusSeconds(120).toString(), lastText = "Now first!")
            } else {
                s
            }
        }
        composeRule.waitForIdle()

        // Agent 12 must now be visible at the top!
        composeRule.onNodeWithText("Agent 12").assertIsDisplayed()
        composeRule.onNodeWithText("Now first!").assertIsDisplayed()
    }
}
