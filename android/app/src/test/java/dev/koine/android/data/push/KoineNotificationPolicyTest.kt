package dev.koine.android.data.push

import dev.koine.android.data.model.ApprovalItem
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KoineNotificationPolicyTest {

    private fun approval(
        summary: String,
        cwd: String = "/workspace/koine",
        truncated: Boolean = false,
    ) = ApprovalItem(
        id = "ap-1",
        agent = "default:agent-1",
        tool = "run_command",
        summary = summary,
        truncated = truncated,
        cwd = cwd,
        expiresAt = "2026-12-27T21:00:00Z",
    )

    @Test
    fun shortSingleLineCommandAllowsApproveAndIncludesToolAndCwd() {
        val item = approval(summary = "cargo test --workspace", cwd = "/workspace/koine")
        assertTrue(KoineNotificationHelper.canApproveFromNotification(item))

        val expanded = KoineNotificationHelper.buildApprovalExpandedText(
            approval = item,
            canApprove = true,
            truncatedLabel = "Truncated",
            tooLongLabel = "Open Koine",
        )
        assertTrue(expanded.contains("run_command"))
        assertTrue(expanded.contains("/workspace/koine"))
        assertTrue(expanded.contains("cargo test --workspace"))
    }

    @Test
    fun serverTruncatedCommandDisablesApproveAndIncludesCwd() {
        val item = approval(summary = "echo hi", cwd = "/srv/app", truncated = true)
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item))

        val expanded = KoineNotificationHelper.buildApprovalExpandedText(
            approval = item,
            canApprove = false,
            truncatedLabel = "Truncated",
            tooLongLabel = "Open Koine",
        )
        assertTrue(expanded.contains("/srv/app"))
        assertTrue(expanded.contains("Truncated"))
    }

    @Test
    fun longCommandDisablesApproveAndPromptsOpenApp() {
        val longCmd = "echo " + "a".repeat(200)
        val item = approval(summary = longCmd, cwd = "/workspace/koine")
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item))

        val expanded = KoineNotificationHelper.buildApprovalExpandedText(
            approval = item,
            canApprove = false,
            truncatedLabel = "Truncated",
            tooLongLabel = "Open Koine",
        )
        assertTrue(expanded.contains("/workspace/koine"))
        assertTrue(expanded.contains("Open Koine"))
    }

    @Test
    fun multilineCommandExceedingLimitDisablesApprove() {
        val multiline = (1..5).joinToString("\n") { "echo line $it" }
        val item = approval(summary = multiline, cwd = "/workspace")
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item))
    }

    @Test
    fun blankCommandDisablesApprove() {
        val item = approval(summary = "   ", cwd = "/workspace")
        assertFalse(KoineNotificationHelper.canApproveFromNotification(item))
    }
}
