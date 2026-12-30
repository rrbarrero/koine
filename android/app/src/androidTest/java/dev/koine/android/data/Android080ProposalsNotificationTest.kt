package dev.koine.android.data

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.os.SystemClock
import android.service.notification.StatusBarNotification
import androidx.test.platform.app.InstrumentationRegistry
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.push.KoineNotificationHelper
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Device verification for proposal push notifications:
 * - One distinct notification per proposal ID.
 * - VISIBILITY_PRIVATE + generic publicVersion with NO proposal text or agent name on lockscreen.
 */
class Android080ProposalsNotificationTest {

    private val context: Context
        get() = InstrumentationRegistry.getInstrumentation().targetContext

    private val manager: NotificationManager
        get() = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    @After
    fun tearDown() {
        manager.cancel(KoineNotificationHelper.proposalTag("pr-notif-1"), "pr-notif-1".hashCode())
        manager.cancel(KoineNotificationHelper.proposalTag("pr-notif-2"), "pr-notif-2".hashCode())
    }

    @Test
    fun postsOnePrivateNotificationPerProposalWithoutLeakingTextToLockscreen() {
        val secretReason = "SECRET_REASON_SHOULD_NEVER_APPEAR_ON_LOCKSCREEN"
        val secretRole = "SECRET_ROLE_TEXT"
        val p1 = Proposal(
            id = "pr-notif-1",
            agent = "team:m-ann",
            state = "open",
            reason = secretReason,
            items = listOf(ProposalItem(kind = "set_role", agent = "m-bob", role = secretRole)),
            version = "v1",
        )
        val p2 = Proposal(
            id = "pr-notif-2",
            agent = "team:m-bob",
            state = "open",
            reason = "Another secret reason",
            items = listOf(
                ProposalItem(kind = "describe_group", group = "ops", description = "Desc"),
                ProposalItem(kind = "rename_group", group = "ops", shownName = "Ops"),
            ),
            version = "v2",
        )

        KoineNotificationHelper.showProposalNotification(context, p1)
        KoineNotificationHelper.showProposalNotification(context, p2)

        val active = awaitProposalNotifications(expectedCount = 2)
        assertEquals(2, active.size)

        val n1 = active.first { it.tag == KoineNotificationHelper.proposalTag("pr-notif-1") }.notification
        assertEquals(Notification.VISIBILITY_PRIVATE, n1.visibility)
        assertNotNull("Expected generic publicVersion for lockscreen", n1.publicVersion)
        assertNotNull("Expected contentIntent to open Proposals", n1.contentIntent)

        val publicTitle = n1.publicVersion.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val publicText = n1.publicVersion.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertTrue(publicTitle.isNotBlank())
        assertTrue(publicText.isNotBlank())
        assertFalse(publicTitle.contains("m-ann"))
        assertFalse(publicText.contains(secretReason))
        assertFalse(publicText.contains(secretRole))

        val privateText = n1.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertFalse(privateText.contains(secretReason))
        assertFalse(privateText.contains(secretRole))
    }

    private fun awaitProposalNotifications(expectedCount: Int): List<StatusBarNotification> {
        val tags = setOf(
            KoineNotificationHelper.proposalTag("pr-notif-1"),
            KoineNotificationHelper.proposalTag("pr-notif-2"),
        )
        val deadline = SystemClock.elapsedRealtime() + 5_000L
        while (SystemClock.elapsedRealtime() < deadline) {
            val found = manager.activeNotifications.filter { it.tag in tags }
            if (found.size == expectedCount) return found
            SystemClock.sleep(50)
        }
        return manager.activeNotifications.filter { it.tag in tags }
    }
}
