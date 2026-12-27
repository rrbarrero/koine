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
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatTarget

object KoineNotificationHelper {

    const val CHANNEL_APPROVALS = "koine_approvals"
    const val CHANNEL_MESSAGES = "koine_messages"
    const val EXTRA_OPEN_TAB = "koine_open_tab"
    const val EXTRA_CHAT_TYPE = "koine_chat_type"
    const val EXTRA_CHAT_ID = "koine_chat_id"
    const val EXTRA_CHAT_NS = "koine_chat_ns"
    const val EXTRA_CHAT_NAME = "koine_chat_name"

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

        manager.createNotificationChannel(approvals)
        manager.createNotificationChannel(messages)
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
        val bodyText = if (approval.truncated) {
            context.getString(R.string.notif_approval_truncated)
        } else {
            approval.summary
        }

        val builder = NotificationCompat.Builder(context, CHANNEL_APPROVALS)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_approval_title, agentName))
            .setContentText(bodyText)
            .setStyle(NotificationCompat.BigTextStyle().bigText(bodyText))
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
                context.getString(R.string.approvals_deny),
                denyPending,
            )
                .setAuthenticationRequired(true)
                .build(),
        )

        // Approve action ONLY when not truncated (also requires unlocking the phone)
        if (!approval.truncated) {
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

    fun showMessageUnreadNotification(
        context: Context,
        unreadTotal: Int,
        targetChat: ChatTarget? = null,
    ) {
        if (!hasNotificationPermission(context) || unreadTotal <= 0) return
        ensureChannels(context)

        val launchIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
            putExtra(EXTRA_OPEN_TAB, "chats")
            when (targetChat) {
                is ChatTarget.Agent -> {
                    putExtra(EXTRA_CHAT_TYPE, "agent")
                    putExtra(EXTRA_CHAT_ID, targetChat.identity)
                }
                is ChatTarget.Group -> {
                    putExtra(EXTRA_CHAT_TYPE, "group")
                    putExtra(EXTRA_CHAT_ID, targetChat.groupId)
                    putExtra(EXTRA_CHAT_NS, targetChat.namespace)
                    putExtra(EXTRA_CHAT_NAME, targetChat.name)
                }
                null -> Unit
            }
        }
        val openIntent = PendingIntent.getActivity(
            context,
            MESSAGE_NOTIF_ID,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val publicNotification = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(context.getString(R.string.notif_public_message_body))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()

        val body = if (unreadTotal == 1) {
            context.getString(R.string.notif_message_unread_one)
        } else {
            context.getString(R.string.notif_message_unread_other, unreadTotal)
        }

        val notification = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.notif_message_title))
            .setContentText(body)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicNotification)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        NotificationManagerCompat.from(context).notify(MESSAGE_NOTIF_ID, notification)
    }

    fun showGenericNotification(context: Context, channelId: String, tag: String?, notifId: Int) {
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = PendingIntent.getActivity(
            context,
            notifId,
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notification = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(context.getString(R.string.notif_generic_body))
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()

        if (tag != null) {
            NotificationManagerCompat.from(context).notify(tag, notifId, notification)
        } else {
            NotificationManagerCompat.from(context).notify(notifId, notification)
        }
    }

    private fun approvalTag(id: String): String = "approval:$id"
    private const val MESSAGE_NOTIF_ID = 42001
}
