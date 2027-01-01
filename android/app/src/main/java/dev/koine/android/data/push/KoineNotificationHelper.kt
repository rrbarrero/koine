package dev.koine.android.data.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.koine.android.MainActivity
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalKind
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.waiting.WaitingLogic

object KoineNotificationHelper {

    const val CHANNEL_APPROVALS = "koine_approvals"
    const val CHANNEL_MESSAGES = "koine_messages"
    const val CHANNEL_PROPOSALS = "koine_proposals"
    const val CHANNEL_WAITING = "koine_waiting"
    const val CHANNEL_UNANSWERED = "koine_unanswered"
    const val EXTRA_OPEN_TAB = "koine_open_tab"
    const val EXTRA_FOCUS_SECTION = "koine_focus_section"
    const val EXTRA_APPROVAL_ID = "koine_approval_id"
    const val EXTRA_CHAT_TYPE = "koine_chat_type"
    const val EXTRA_CHAT_ID = "koine_chat_id"
    const val EXTRA_CHAT_NS = "koine_chat_ns"
    const val EXTRA_CHAT_NAME = "koine_chat_name"
    const val EXTRA_DRAFT_TEXT = "koine_draft_text"

    fun ensureChannels(context: Context) {
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        val approvals = NotificationChannel(
            CHANNEL_APPROVALS,
            context.getString(R.string.notif_channel_approvals),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = context.getString(R.string.notif_channel_approvals_desc)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        val messages = NotificationChannel(
            CHANNEL_MESSAGES,
            context.getString(R.string.notif_channel_messages),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = context.getString(R.string.notif_channel_messages_desc)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        val proposals = NotificationChannel(
            CHANNEL_PROPOSALS,
            context.getString(R.string.notif_channel_proposals),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = context.getString(R.string.notif_channel_proposals_desc)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        val waiting = NotificationChannel(
            CHANNEL_WAITING,
            context.getString(R.string.notif_channel_waiting),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = context.getString(R.string.notif_channel_waiting_desc)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        val unanswered = NotificationChannel(
            CHANNEL_UNANSWERED,
            context.getString(R.string.notif_channel_unanswered),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = context.getString(R.string.notif_channel_unanswered_desc)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        manager.createNotificationChannel(approvals)
        manager.createNotificationChannel(messages)
        manager.createNotificationChannel(proposals)
        manager.createNotificationChannel(waiting)
        manager.createNotificationChannel(unanswered)
    }

    fun hasNotificationPermission(context: Context): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
        } else {
            true
        }
    }

    fun showApprovalNotification(context: Context, approval: ApprovalItem) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            approval.id.hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                putExtra(EXTRA_OPEN_TAB, "approvals")
                putExtra(EXTRA_APPROVAL_ID, approval.id)
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        // Lockscreen public version NEVER includes commands or agent names.
        val publicNotification = NotificationCompat.Builder(context, CHANNEL_APPROVALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_public_approval_title))
            .setContentText(context.getString(R.string.notif_public_approval_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val agentName = approval.agent.substringAfter(':', approval.agent)
        val canApprove = canApproveFromNotification(approval)
        val kind = ApprovalLogic.kindOf(approval)
        // The title already says it is a plan or a question: not the tool's own name.
        val worded = if (kind == ApprovalKind.Command) approval else approval.copy(tool = "")
        val openLabel = context.getString(
            when (kind) {
                ApprovalKind.Plan -> R.string.notif_approval_read_plan
                ApprovalKind.Question -> R.string.notif_approval_answer
                ApprovalKind.Command -> R.string.notif_approval_too_long
            },
        )
        val contentText = if (kind == ApprovalKind.Command) {
            buildApprovalCollapsedText(
                approval = worded,
                canApprove = canApprove,
                truncatedLabel = context.getString(R.string.notif_approval_truncated),
                tooLongLabel = openLabel,
            )
        } else {
            worded.summary.trim().replace('\n', ' ').take(MAX_NOTIF_TITLE_CHARS).ifEmpty { openLabel }
        }
        val expandedText = buildApprovalExpandedText(
            approval = worded,
            canApprove = canApprove,
            truncatedLabel = context.getString(R.string.notif_approval_truncated),
            tooLongLabel = openLabel,
        )

        val builder = NotificationCompat.Builder(context, CHANNEL_APPROVALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(
                context.getString(
                    when (kind) {
                        ApprovalKind.Plan -> R.string.notif_approval_plan_title
                        ApprovalKind.Question -> R.string.notif_approval_question_title
                        ApprovalKind.Command -> R.string.notif_approval_title
                    },
                    agentName,
                ),
            )
            .setContentText(contentText)
            .setStyle(NotificationCompat.BigTextStyle().bigText(expandedText))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)

        // Deny action (requires unlocking the phone)
        val denyPending = PendingIntent.getBroadcast(
            context,
            ("deny:" + approval.id).hashCode(),
            ApprovalActionReceiver.createIntent(context, approval.id, approved = false),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        builder.addAction(
            NotificationCompat.Action.Builder(
                0,
                context.getString(
                    when (kind) {
                        ApprovalKind.Plan -> R.string.approvals_plan_deny
                        ApprovalKind.Question -> R.string.approvals_question_deny
                        ApprovalKind.Command -> R.string.approvals_deny
                    },
                ),
                denyPending,
            )
                .setAuthenticationRequired(true)
                .build(),
        )

        // Approve action ONLY when the full command fits cleanly in the expanded notification
        if (canApprove) {
            val approvePending = PendingIntent.getBroadcast(
                context,
                ("approve:" + approval.id).hashCode(),
                ApprovalActionReceiver.createIntent(context, approval.id, approved = true),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            builder.addAction(
                NotificationCompat.Action.Builder(
                    0,
                    context.getString(R.string.approvals_approve),
                    approvePending,
                )
                    .setAuthenticationRequired(true)
                    .build(),
            )
        }

        NotificationManagerCompat.from(context)
            .notify(approvalTag(approval.id), approval.id.hashCode(), builder.build())
    }

    fun cancelApprovalNotification(context: Context, approvalId: String) {
        NotificationManagerCompat.from(context)
            .cancel(approvalTag(approvalId), approvalId.hashCode())
    }

    /**
     * Replaces an existing approval notification with a non-actionable feedback message
     * (e.g. network failure, expired session, or 409 already resolved).
     */
    fun showApprovalActionFeedbackNotification(
        context: Context,
        approvalId: String,
        message: String,
    ) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            approvalId.hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                putExtra(EXTRA_OPEN_TAB, "approvals")
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val publicNotification = NotificationCompat.Builder(context, CHANNEL_APPROVALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(context.getString(R.string.notif_generic_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val notification = NotificationCompat.Builder(context, CHANNEL_APPROVALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(message)
            .setStyle(NotificationCompat.BigTextStyle().bigText(message))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context)
            .notify(approvalTag(approvalId), approvalId.hashCode(), notification)
    }

    fun proposalTag(proposalId: String): String = "proposal:$proposalId"

    fun waitingTag(waitingId: String): String = "waiting:$waitingId"

    /**
     * Shows one high-priority notification per waiting alert.
     * Contract 6.2:
     * - Lockscreen publicVersion NEVER includes agent name, tool, or command.
     * - Notification NEVER includes `command`.
     * - Tapping opens the agent's chat.
     */
    fun showWaitingNotification(context: Context, alert: WaitingAlert) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            waitingTag(alert.id).hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                putExtra(EXTRA_CHAT_TYPE, "agent")
                putExtra(EXTRA_CHAT_ID, alert.agent)
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val publicNotification = NotificationCompat.Builder(context, CHANNEL_WAITING)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_public_waiting_title))
            .setContentText(context.getString(R.string.notif_public_waiting_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val agentName = alert.agent.substringAfter(':', alert.agent)
        val since = WaitingLogic.formatSince(alert.since)
        val body = when (alert.kind) {
            "unread" -> {
                val count = alert.count.coerceAtLeast(1)
                if (count == 1) {
                    context.getString(R.string.waiting_reason_unread_one, since)
                } else {
                    context.getString(R.string.waiting_reason_unread_many, count, since)
                }
            }
            "terminal" -> context.getString(R.string.waiting_reason_terminal, since)
            "stopped" -> {
                val host = alert.session?.host.orEmpty()
                if (host.isBlank()) {
                    context.getString(R.string.waiting_reason_stopped_unknown, since)
                } else {
                    context.getString(R.string.waiting_reason_stopped, host, since)
                }
            }
            else -> context.getString(R.string.waiting_reason_generic, since)
        }

        val notification = NotificationCompat.Builder(context, CHANNEL_WAITING)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(
                context.getString(
                    if (alert.kind == "stopped") R.string.notif_stopped_title else R.string.notif_waiting_title,
                    agentName,
                ),
            )
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context)
            .notify(waitingTag(alert.id), alert.id.hashCode(), notification)
    }

    fun cancelWaitingNotification(context: Context, waitingId: String) {
        NotificationManagerCompat.from(context)
            .cancel(waitingTag(waitingId), waitingId.hashCode())
    }

    fun unansweredTag(unansweredId: String): String = "unanswered:$unansweredId"

    /**
     * Shows one notification per unanswered approval request.
     * Contract 6.3:
     * - NEVER includes `command` in the notification (neither private nor public).
     * - Lockscreen publicVersion NEVER includes agent name or tool.
     * - Tapping opens Approvals scrolled to the Unanswered section.
     */
    fun showUnansweredNotification(context: Context, item: UnansweredConfirmation) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            unansweredTag(item.id).hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                putExtra(EXTRA_OPEN_TAB, "approvals")
                putExtra(EXTRA_FOCUS_SECTION, "unanswered")
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val publicNotification = NotificationCompat.Builder(context, CHANNEL_UNANSWERED)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_public_unanswered_title))
            .setContentText(context.getString(R.string.notif_public_unanswered_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val agentName = item.agent.substringAfter(':', item.agent)
        val body = if (item.notRun) {
            context.getString(R.string.notif_unanswered_body_not_run)
        } else {
            context.getString(R.string.notif_unanswered_body_unknown)
        }

        val notification = NotificationCompat.Builder(context, CHANNEL_UNANSWERED)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_unanswered_title, agentName))
            .setContentText(body)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context)
            .notify(unansweredTag(item.id), item.id.hashCode(), notification)
    }

    fun cancelUnansweredNotification(context: Context, unansweredId: String) {
        NotificationManagerCompat.from(context)
            .cancel(unansweredTag(unansweredId), unansweredId.hashCode())
    }

    /**
     * Cancels any posted unanswered notifications whose request ID is no longer
     * present in [activeIds] (resolved or dismissed).
     */
    fun reconcileUnansweredNotifications(context: Context, activeIds: Set<String>) {
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val prefix = "unanswered:"
        for (sbn in manager.activeNotifications) {
            val tag = sbn.tag ?: continue
            if (tag.startsWith(prefix)) {
                val id = tag.removePrefix(prefix)
                if (id !in activeIds) {
                    manager.cancel(tag, sbn.id)
                }
            }
        }
    }

    /**
     * Shows one notification per proposal. Lockscreen publicVersion NEVER includes
     * proposal text, reason, or agent name; tapping opens the Proposals list.
     */
    fun showProposalNotification(context: Context, proposal: Proposal) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            proposalTag(proposal.id).hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                putExtra(EXTRA_OPEN_TAB, "proposals")
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val publicNotification = NotificationCompat.Builder(context, CHANNEL_PROPOSALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_public_proposal_title))
            .setContentText(context.getString(R.string.notif_public_proposal_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val agentName = proposal.agent.substringAfter(':', proposal.agent)
        val count = proposal.items.size.coerceAtLeast(1)
        val body = if (count == 1) {
            context.getString(R.string.notif_proposal_body_one)
        } else {
            context.getString(R.string.notif_proposal_body_many, count)
        }

        val notification = NotificationCompat.Builder(context, CHANNEL_PROPOSALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_proposal_title, agentName))
            .setContentText(body)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context)
            .notify(proposalTag(proposal.id), proposal.id.hashCode(), notification)
    }

    fun showGenericNotification(context: Context, channelId: String, tag: String?, notifId: Int) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            notifId,
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
                when (channelId) {
                    CHANNEL_PROPOSALS -> putExtra(EXTRA_OPEN_TAB, "proposals")
                    CHANNEL_WAITING -> putExtra(EXTRA_OPEN_TAB, "approvals")
                    CHANNEL_UNANSWERED -> {
                        putExtra(EXTRA_OPEN_TAB, "approvals")
                        putExtra(EXTRA_FOCUS_SECTION, "unanswered")
                    }
                }
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val genericTitle = when (channelId) {
            CHANNEL_PROPOSALS -> context.getString(R.string.notif_public_proposal_title)
            CHANNEL_WAITING -> context.getString(R.string.notif_public_waiting_title)
            CHANNEL_UNANSWERED -> context.getString(R.string.notif_public_unanswered_title)
            else -> context.getString(R.string.app_name)
        }
        val genericBody = when (channelId) {
            CHANNEL_PROPOSALS -> context.getString(R.string.notif_public_proposal_body)
            CHANNEL_WAITING -> context.getString(R.string.notif_public_waiting_body)
            CHANNEL_UNANSWERED -> context.getString(R.string.notif_public_unanswered_body)
            else -> context.getString(R.string.notif_generic_body)
        }

        val publicNotification = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(genericTitle)
            .setContentText(genericBody)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val notification = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(genericTitle)
            .setContentText(genericBody)
            .setPriority(
                if (channelId == CHANNEL_WAITING || channelId == CHANNEL_APPROVALS) {
                    NotificationCompat.PRIORITY_HIGH
                } else {
                    NotificationCompat.PRIORITY_DEFAULT
                },
            )
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        if (tag != null) {
            NotificationManagerCompat.from(context).notify(tag, notifId, notification)
        } else {
            NotificationManagerCompat.from(context).notify(notifId, notification)
        }
    }

    internal const val MAX_NOTIF_APPROVE_COMMAND_CHARS = 160
    internal const val MAX_NOTIF_APPROVE_COMMAND_LINES = 4
    internal const val MAX_NOTIF_APPROVE_TOTAL_CHARS = 260
    internal const val MAX_NOTIF_APPROVE_TOTAL_LINES = 6
    private const val MAX_NOTIF_TITLE_CHARS = 200

    /**
     * Never allow approving from a notification unless the entire command fits cleanly
     * in Android's expanded BigTextStyle without truncation or clipping.
     */
    fun canApproveFromNotification(approval: ApprovalItem): Boolean {
        if (approval.truncated) return false
        // A plan, a long command or a question is read and answered in the app.
        if (ApprovalLogic.needsReview(approval)) return false
        val command = approval.summary.trim()
        if (command.isEmpty()) return false
        val commandLines = command.lines()
        if (command.length > MAX_NOTIF_APPROVE_COMMAND_CHARS) return false
        if (commandLines.size > MAX_NOTIF_APPROVE_COMMAND_LINES) return false
        val header = buildApprovalHeader(approval)
        val totalChars = command.length + header.length
        val totalLines = commandLines.size + if (header.isNotEmpty()) 1 else 0
        if (totalChars > MAX_NOTIF_APPROVE_TOTAL_CHARS) return false
        if (totalLines > MAX_NOTIF_APPROVE_TOTAL_LINES) return false
        return true
    }

    internal fun buildApprovalHeader(approval: ApprovalItem): String {
        val tool = approval.tool.trim()
        val cwd = approval.cwd.trim()
        return when {
            tool.isNotEmpty() && cwd.isNotEmpty() -> "$tool · $cwd"
            tool.isNotEmpty() -> tool
            cwd.isNotEmpty() -> cwd
            else -> ""
        }
    }

    internal fun buildApprovalCollapsedText(
        approval: ApprovalItem,
        canApprove: Boolean,
        truncatedLabel: String,
        tooLongLabel: String,
    ): String {
        val tool = approval.tool.trim()
        val prefix = if (tool.isNotEmpty()) "$tool: " else ""
        if (approval.truncated) return "$prefix$truncatedLabel"
        if (!canApprove) return "$prefix$tooLongLabel"
        val command = approval.summary.trim().replace('\n', ' ')
        val cwd = approval.cwd.trim()
        return if (cwd.isNotEmpty()) "$prefix$command · $cwd" else "$prefix$command"
    }

    internal fun buildApprovalExpandedText(
        approval: ApprovalItem,
        canApprove: Boolean,
        truncatedLabel: String,
        tooLongLabel: String,
    ): String {
        val header = buildApprovalHeader(approval)
        val command = approval.summary.trim()
        val parts = mutableListOf<String>()
        if (header.isNotEmpty()) {
            parts += header
        }
        when {
            approval.truncated -> parts += truncatedLabel
            canApprove -> parts += command
            else -> {
                if (command.isNotEmpty()) {
                    val previewLines = command.lines().take(2).joinToString("\n")
                    val preview = if (previewLines.length > 120) {
                        previewLines.take(119).trimEnd() + "…"
                    } else if (command.lines().size > 2 || command.length > previewLines.length) {
                        previewLines.trimEnd() + "…"
                    } else {
                        previewLines
                    }
                    parts += preview
                }
                parts += tooLongLabel
            }
        }
        return parts.joinToString("\n")
    }

    private fun approvalTag(id: String): String = "approval:$id"
}
