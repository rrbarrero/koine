package dev.koine.android.ui.approvals

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.theme.KoineTheme
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import java.time.Instant

class ApprovalsScreenTest {

    @get:Rule
    val composeRule = createComposeRule()

    private fun futureIso(): String = Instant.now().plusSeconds(120).toString()

    @Test
    fun approveAndDenyFlowsWorkAndTruncatedHidesApprove() {
        var approvedId: String? = null
        var deniedPair: Pair<String, String?>? = null

        val normal = ApprovalItem(
            id = "apr-normal",
            agent = "default:codex-1",
            conversation = "conv-1",
            tool = "Bash",
            summary = "git status && cargo test",
            truncated = false,
            cwd = "/workspace/koine",
            expiresAt = futureIso(),
        )
        val truncated = ApprovalItem(
            id = "apr-trunc",
            agent = "default:opencode-1",
            conversation = "conv-oc",
            tool = "Bash",
            summary = "very long truncated command...",
            truncated = true,
            cwd = "/workspace/other-repo",
            expiresAt = futureIso(),
        )
        val cards = mapOf(
            "default:codex-1" to AgentCard(
                id = "codex-1",
                namespace = "default",
                kind = "codex",
                host = "cachyos",
                alias = "bloom",
                online = true,
            ),
            "default:opencode-1" to AgentCard(
                id = "opencode-1",
                namespace = "default",
                kind = "opencode",
                host = "ser5",
                alias = "wisp",
                online = true,
            ),
        )

        composeRule.setContent {
            KoineTheme(darkTheme = false) {
                ApprovalsScreen(
                    approvals = listOf(normal, truncated),
                    cards = cards,
                    hostLabels = mapOf("cachyos" to "Workstation"),
                    isLoading = false,
                    decidingIds = emptySet(),
                    errorMessage = null,
                    onRefresh = {},
                    onApprove = { approvedId = it.id },
                    onDeny = { item, reason -> deniedPair = item.id to reason },
                    onDismissError = {},
                )
            }
        }

        // Full command & cwd visible
        composeRule.onNodeWithText("git status && cargo test").assertIsDisplayed()
        composeRule.onNodeWithText("/workspace/koine").assertIsDisplayed()

        // Approve normal item
        composeRule.onNodeWithTag("approve_btn_apr-normal").performClick()
        assertEquals("apr-normal", approvedId)

        // Truncated item must NOT have an Approve button
        composeRule.onNodeWithTag("approve_btn_apr-trunc").assertDoesNotExist()

        // Deny truncated item with reason
        composeRule.onNodeWithTag("deny_btn_apr-trunc").performClick()
        composeRule.onNodeWithTag("deny_reason_input").performTextInput("Run locally instead")
        composeRule.onNodeWithTag("deny_confirm_btn").performClick()
        assertEquals("apr-trunc" to "Run locally instead", deniedPair)
    }
}
