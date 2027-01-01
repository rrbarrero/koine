package dev.koine.android.ui.approvals

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalKind
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.components.WaitingAlertCard
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineCodeStyle
import dev.koine.android.ui.theme.KoineTheme
import kotlinx.coroutines.delay
import java.time.Instant
import kotlin.math.max

data class ApprovalCardDisplay(
    val approval: ApprovalItem,
    val agentName: String,
    val agentKind: String?,
    val machineLabel: String?,
    val sameConversationPendingCount: Int,
)

@Composable
fun ApprovalsScreen(
    approvals: List<ApprovalItem>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    isLoading: Boolean,
    decidingIds: Set<String>,
    errorMessage: String?,
    onRefresh: () -> Unit,
    onApprove: (ApprovalItem) -> Unit,
    onDeny: (ApprovalItem, String?) -> Unit,
    onDismissError: () -> Unit,
    onReview: (ApprovalItem) -> Unit = {},
    waitingAlerts: List<WaitingAlert> = emptyList(),
    unansweredConfirmations: List<UnansweredConfirmation> = emptyList(),
    retryingUnansweredIds: Set<String> = emptySet(),
    dismissingUnansweredIds: Set<String> = emptySet(),
    unansweredErrorMessage: String? = null,
    focusUnansweredSection: Boolean = false,
    onConsumedFocusUnanswered: () -> Unit = {},
    onDismissUnansweredError: () -> Unit = {},
    onRetryUnanswered: (UnansweredConfirmation) -> Unit = {},
    onDismissUnanswered: (UnansweredConfirmation) -> Unit = {},
    onOpenChat: (ChatTarget.Agent) -> Unit = {},
    extraSections: (LazyListScope.() -> Unit)? = null,
    onOpenRecord: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    var nowEpochMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var pendingDenyTarget by remember { mutableStateOf<ApprovalItem?>(null) }
    var pendingDismissUnanswered by remember { mutableStateOf<UnansweredConfirmation?>(null) }
    val listState = rememberLazyListState()
    val coroutineScope = rememberCoroutineScope()

    LaunchedEffect(approvals.isNotEmpty()) {
        while (approvals.isNotEmpty()) {
            nowEpochMs = System.currentTimeMillis()
            delay(1_000L)
        }
    }

    val conversationCounts = remember(approvals) {
        approvals
            .filter { it.conversation.isNotBlank() }
            .groupingBy { "${it.agent}|${it.conversation}" }
            .eachCount()
    }

    val displayItems = remember(approvals, cards, hostLabels, conversationCounts) {
        approvals.map { item ->
            val card = cards[item.agent]
            val agentName = card?.displayName ?: item.agent.substringAfter(':', item.agent)
            val machineLabel = card?.host?.takeIf { it.isNotBlank() }?.let { host ->
                hostLabels[host]?.takeIf { it.isNotBlank() } ?: host
            }
            val convKey = "${item.agent}|${item.conversation}"
            ApprovalCardDisplay(
                approval = item,
                agentName = agentName,
                agentKind = card?.kind,
                machineLabel = machineLabel,
                sameConversationPendingCount = conversationCounts[convKey] ?: 1,
            )
        }
    }

    val unseen = LocalManagementActions.current.unseen

    LaunchedEffect(focusUnansweredSection, unansweredConfirmations.size) {
        if (focusUnansweredSection && unansweredConfirmations.isNotEmpty()) {
            val activeWaitingCount = waitingAlerts.count { it.calls }
            val waitingHeaderSlots = if (activeWaitingCount > 0) 1 else 0
            val idx = 1 +
                (if (errorMessage != null) 1 else 0) +
                displayItems.size +
                waitingHeaderSlots + waitingAlerts.size
            listState.animateScrollToItem(idx)
            onConsumedFocusUnanswered()
        }
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item(key = "header_summary") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = stringResource(R.string.approvals_title),
                        style = MaterialTheme.typography.headlineMedium,
                        color = MaterialTheme.colorScheme.onBackground,
                    )
                    if (approvals.isNotEmpty()) {
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = colors.amberSoft,
                            border = BorderStroke(1.dp, colors.amberBorder),
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(7.dp)
                                        .clip(CircleShape)
                                        .background(colors.amber),
                                )
                                Text(
                                    text = if (approvals.size == 1) {
                                        stringResource(R.string.approvals_pending_count_one)
                                    } else {
                                        stringResource(R.string.approvals_pending_count_other, approvals.size)
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.amberInk,
                                )
                            }
                        }
                    }
                }

                Row {
                    IconButton(onClick = onOpenRecord, modifier = Modifier.testTag("open_record")) {
                        Icon(
                            imageVector = Icons.Outlined.History,
                            contentDescription = stringResource(R.string.record_title),
                            tint = colors.mutedForeground,
                        )
                    }
                    IconButton(onClick = onRefresh) {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = stringResource(R.string.approvals_refresh_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                }
            }
        }

        if (errorMessage != null) {
            item(key = "error_banner") {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = colors.dangerSoft,
                    border = BorderStroke(1.dp, colors.dangerBorder),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = errorMessage,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.dangerInk,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(onClick = {
                            onDismissError()
                            onRefresh()
                        }) {
                            Text(
                                text = stringResource(R.string.action_retry),
                                color = colors.dangerInk,
                            )
                        }
                    }
                }
            }
        }

        val nothingToShow = displayItems.isEmpty() && waitingAlerts.isEmpty() && unansweredConfirmations.isEmpty()
        if (isLoading && nothingToShow) {
            items(2, key = { "skeleton_$it" }) {
                ApprovalSkeletonCard()
            }
        } else if (nothingToShow) {
            item(key = "empty_state") {
                ApprovalsEmptyState()
            }
        } else {
            if (displayItems.isNotEmpty()) {
                items(displayItems, key = { it.approval.id }) { item ->
                    ApprovalCard(
                        display = item,
                        nowEpochMs = nowEpochMs,
                        isDeciding = item.approval.id in decidingIds,
                        onApprove = { onApprove(item.approval) },
                        onRequestDeny = { pendingDenyTarget = item.approval },
                        onReview = { onReview(item.approval) },
                    )
                }
            }

            if (waitingAlerts.isNotEmpty()) {
                waitingAlertsSection(
                    waitingAlerts = waitingAlerts,
                    cards = cards,
                    hostLabels = hostLabels,
                    nowMs = nowEpochMs,
                    onOpenChat = onOpenChat,
                )
            }

            if (unansweredConfirmations.isNotEmpty()) {
                unansweredConfirmationsSection(
                    items = unansweredConfirmations,
                    cards = cards,
                    hostLabels = hostLabels,
                    retryingIds = retryingUnansweredIds,
                    dismissingIds = dismissingUnansweredIds,
                    errorMessage = unansweredErrorMessage,
                    nowMs = nowEpochMs,
                    onDismissError = onDismissUnansweredError,
                    onRetry = onRetryUnanswered,
                    onJumpToApproval = { targetId ->
                        val approvalIdx = displayItems.indexOfFirst { it.approval.id == targetId }
                        if (approvalIdx >= 0) {
                            val listIdx = 1 + (if (errorMessage != null) 1 else 0) + approvalIdx
                            coroutineScope.launch { listState.animateScrollToItem(listIdx) }
                        }
                    },
                    onRequestDismiss = { pendingDismissUnanswered = it },
                )
            }
        }

        items(unseen, key = { "unseen_${it.agent}" }) { one ->
            UnseenCard(one, cards[one.agent]?.displayName ?: one.agent.substringAfter(':', one.agent))
        }

        extraSections?.invoke(this)

        item(key = "bottom_spacer") {
            Spacer(Modifier.height(12.dp))
        }
    }

    val target = pendingDenyTarget
    if (target != null) {
        val targetDisplay = displayItems.find { it.approval.id == target.id }
        val showOpenCodeWarning =
            targetDisplay?.agentKind.equals("opencode", ignoreCase = true) &&
                (targetDisplay?.sameConversationPendingCount ?: 1) > 1
        DenyReasonDialog(
            otherPendingInOpenCode = if (showOpenCodeWarning) {
                (targetDisplay?.sameConversationPendingCount ?: 1) - 1
            } else {
                0
            },
            onDismiss = { pendingDenyTarget = null },
            onConfirm = { reason ->
                pendingDenyTarget = null
                onDeny(target, reason)
            },
        )
    }

    val toDismiss = pendingDismissUnanswered
    if (toDismiss != null) {
        DismissUnansweredConfirmDialog(
            onDismiss = { pendingDismissUnanswered = null },
            onConfirm = {
                pendingDismissUnanswered = null
                onDismissUnanswered(toDismiss)
            },
        )
    }
}

@Composable
fun ApprovalCard(
    display: ApprovalCardDisplay,
    nowEpochMs: Long,
    isDeciding: Boolean,
    onApprove: () -> Unit,
    onRequestDeny: () -> Unit,
    modifier: Modifier = Modifier,
    onReview: () -> Unit = {},
) {
    val colors = KoineTheme.colors
    val haptic = LocalHapticFeedback.current
    val context = LocalContext.current
    val item = display.approval
    val remainingSec = computeRemainingSeconds(item.expiresAt, nowEpochMs)
    val isExpired = remainingSec != null && remainingSec <= 0L
    val isUrgent = item.askedAt == null && remainingSec != null && remainingSec in 1L..20L
    val kind = ApprovalLogic.kindOf(item)
    val needsReview = ApprovalLogic.needsReview(item)
    var copiedFeedback by remember { mutableStateOf(false) }

    LaunchedEffect(copiedFeedback) {
        if (copiedFeedback) {
            delay(1_800L)
            copiedFeedback = false
        }
    }

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .testTag("approval_card_${item.id}"),
        shape = RoundedCornerShape(18.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = if (isUrgent) colors.dangerBorder else colors.amberBorder.copy(alpha = 0.7f),
        ),
        shadowElevation = 2.dp,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // Top metadata row: Agent + Machine + Countdown
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = display.agentName,
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (!display.agentKind.isNullOrBlank()) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = colors.brandSoft,
                            ) {
                                Text(
                                    text = display.agentKind,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.brandInk,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                )
                            }
                        }
                    }

                    if (!display.machineLabel.isNullOrBlank()) {
                        Text(
                            text = display.machineLabel,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.mutedForeground,
                        )
                    }
                }

                Spacer(Modifier.width(8.dp))

                ApprovalClock(item, nowEpochMs)
            }

            // Working directory (full path visible)
            if (item.cwd.isNotBlank()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .background(colors.cardSubtle)
                        .border(1.dp, colors.border, RoundedCornerShape(10.dp))
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.Top,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Folder,
                        contentDescription = stringResource(R.string.approvals_cwd_label),
                        tint = colors.mutedForeground,
                        modifier = Modifier
                            .padding(top = 1.dp)
                            .size(16.dp),
                    )
                    Text(
                        text = item.cwd,
                        style = KoineCodeSmallStyle,
                        color = colors.mutedForeground,
                    )
                }
            }

            // Full command / summary in Martian Mono
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.codeBackground)
                    .border(1.dp, colors.border, RoundedCornerShape(12.dp))
                    .padding(start = 12.dp, top = 8.dp, end = 6.dp, bottom = 12.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            tint = colors.mutedForeground,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = approvalToolLabel(item),
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.mutedForeground,
                        )
                    }

                    if (!needsReview) IconButton(
                        onClick = {
                            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            clipboard.setPrimaryClip(ClipData.newPlainText("koine-command", item.summary))
                            haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            copiedFeedback = true
                        },
                        modifier = Modifier.size(40.dp),
                    ) {
                        Icon(
                            imageVector = if (copiedFeedback) Icons.Outlined.CheckCircle else Icons.Outlined.ContentCopy,
                            contentDescription = stringResource(R.string.approvals_copy_cd),
                            tint = if (copiedFeedback) colors.online else colors.mutedForeground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }

                Text(
                    text = item.summary,
                    style = if (kind == ApprovalKind.Command) KoineCodeStyle else MaterialTheme.typography.titleMedium,
                    color = colors.codeForeground,
                    // Its own screen shows the rest; here only what it is about.
                    maxLines = if (needsReview) 6 else Int.MAX_VALUE,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(end = 6.dp),
                )
            }

            // Truncated warning (disables Approve completely)
            if (item.truncated) {
                WarningBox(
                    title = stringResource(R.string.approvals_truncated_title),
                    body = stringResource(R.string.approvals_truncated_body),
                    isDanger = true,
                )
            }

            // OpenCode multi-denial warning
            if (display.agentKind.equals("opencode", ignoreCase = true) &&
                display.sameConversationPendingCount > 1
            ) {
                val otherCount = display.sameConversationPendingCount - 1
                WarningBox(
                    title = null,
                    body = pluralStringResource(
                        R.plurals.approvals_opencode_multi_warning,
                        otherCount,
                        otherCount,
                    ),
                    isDanger = false,
                )
            }

            if (needsReview) {
                Button(
                    onClick = onReview,
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.brand,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 50.dp)
                        .testTag("review_btn_${item.id}"),
                ) {
                    Text(
                        text = stringResource(
                            when (kind) {
                                ApprovalKind.Plan -> R.string.approvals_plan_read
                                ApprovalKind.Question -> R.string.approvals_question_answer
                                ApprovalKind.Command -> R.string.approvals_command_read
                            },
                        ),
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
                return@Column
            }

            if (ApprovalLogic.waitsInTerminal(item)) {
                Text(
                    text = stringResource(R.string.approvals_also_in_terminal),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }

            // Large, well-separated action buttons with haptic feedback
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        onRequestDeny()
                    },
                    enabled = !isDeciding,
                    modifier = Modifier
                        .weight(1f)
                        .height(50.dp)
                        .testTag("deny_btn_${item.id}"),
                    shape = RoundedCornerShape(14.dp),
                    border = BorderStroke(1.dp, colors.dangerBorder),
                    colors = ButtonDefaults.outlinedButtonColors(
                        contentColor = colors.dangerInk,
                        containerColor = colors.dangerSoft.copy(alpha = 0.45f),
                    ),
                ) {
                    if (isDeciding) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.dangerInk,
                        )
                    } else {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = stringResource(R.string.approvals_deny),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                }

                if (!item.truncated) {
                    Button(
                        onClick = {
                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                            onApprove()
                        },
                        enabled = !isDeciding && !isExpired,
                        modifier = Modifier
                            .weight(1f)
                            .height(50.dp)
                            .testTag("approve_btn_${item.id}"),
                        shape = RoundedCornerShape(14.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.brand,
                            contentColor = MaterialTheme.colorScheme.onPrimary,
                        ),
                    ) {
                        if (isDeciding) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = MaterialTheme.colorScheme.onPrimary,
                            )
                            Spacer(Modifier.width(8.dp))
                            Text(
                                text = stringResource(R.string.approvals_deciding),
                                style = MaterialTheme.typography.labelLarge,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.CheckCircle,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                            Text(
                                text = stringResource(R.string.approvals_approve),
                                style = MaterialTheme.typography.labelLarge,
                            )
                        }
                    }
                }
            }
        }
    }
}

/** What is asked, in words: Claude Code names its plans and questions as tools. */
@Composable
internal fun approvalToolLabel(item: ApprovalItem): String = when (ApprovalLogic.kindOf(item)) {
    ApprovalKind.Plan -> stringResource(R.string.approvals_tool_plan)
    ApprovalKind.Question -> stringResource(R.string.approvals_tool_question)
    ApprovalKind.Command -> item.tool.ifBlank { stringResource(R.string.approvals_command_label) }
}

internal fun denyLabel(kind: ApprovalKind): Int = when (kind) {
    ApprovalKind.Plan -> R.string.approvals_plan_deny
    ApprovalKind.Question -> R.string.approvals_question_deny
    ApprovalKind.Command -> R.string.approvals_deny
}

/** "12 min", "1 h 5 min", or "now". */
@Composable
internal fun shortAge(minutes: Long): String = when {
    minutes < 1 -> stringResource(R.string.approvals_age_now)
    minutes < 60 -> stringResource(R.string.approvals_age_minutes, minutes)
    else -> stringResource(R.string.approvals_age_hours, minutes / 60, minutes % 60)
}

/** Since when it asks, if it also waits in its terminal; the others, how long is left. */
@Composable
internal fun ApprovalClock(item: ApprovalItem, nowMs: Long) {
    val minutes = ApprovalLogic.minutesSinceAsked(item, nowMs)
    if (minutes == null) {
        CountdownBadge(computeRemainingSeconds(item.expiresAt, nowMs))
        return
    }
    val colors = KoineTheme.colors
    val age = shortAge(minutes)
    ClockBadge(
        text = if (minutes < 1) age else stringResource(R.string.approvals_asked_ago, age),
        description = if (minutes < 1) {
            stringResource(R.string.approvals_asked_now_cd)
        } else {
            stringResource(R.string.approvals_asked_ago_cd, age)
        },
        background = colors.cardSubtle,
        ink = colors.mutedForeground,
    )
}

@Composable
private fun CountdownBadge(remainingSeconds: Long?) {
    val isExpired = remainingSeconds != null && remainingSeconds <= 0L
    val isUrgent = remainingSeconds != null && remainingSeconds in 1L..20L
    val isWarn = remainingSeconds != null && remainingSeconds in 21L..60L
    val colors = KoineTheme.colors
    val bg = when {
        isExpired || isUrgent -> colors.dangerSoft
        isWarn -> colors.amberSoft
        else -> colors.cardSubtle
    }
    val ink = when {
        isExpired || isUrgent -> colors.dangerInk
        isWarn -> colors.amberInk
        else -> colors.mutedForeground
    }
    val text = when {
        remainingSeconds == null -> "--:--"
        isExpired -> stringResource(R.string.approvals_expired)
        else -> formatDuration(remainingSeconds)
    }
    val cd = if (isExpired) {
        stringResource(R.string.approvals_expired)
    } else {
        stringResource(R.string.approvals_expires_in, text)
    }
    ClockBadge(text = text, description = cd, background = bg, ink = ink)
}

@Composable
private fun ClockBadge(text: String, description: String, background: Color, ink: Color) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = background,
        modifier = Modifier.semantics { contentDescription = description },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Schedule,
                contentDescription = null,
                tint = ink,
                modifier = Modifier.size(13.dp),
            )
            Text(
                text = text,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                color = ink,
            )
        }
    }
}

@Composable
internal fun WarningBox(
    title: String?,
    body: String,
    isDanger: Boolean,
) {
    val colors = KoineTheme.colors
    val bg = if (isDanger) colors.dangerSoft else colors.amberSoft
    val border = if (isDanger) colors.dangerBorder else colors.amberBorder
    val ink = if (isDanger) colors.dangerInk else colors.amberInk

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(bg)
            .border(1.dp, border, RoundedCornerShape(12.dp))
            .padding(12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Icon(
            imageVector = Icons.Outlined.WarningAmber,
            contentDescription = null,
            tint = ink,
            modifier = Modifier
                .padding(top = 1.dp)
                .size(18.dp),
        )
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (!title.isNullOrBlank()) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.labelLarge,
                    color = ink,
                )
            }
            Text(
                text = body,
                style = MaterialTheme.typography.bodySmall,
                color = ink,
            )
        }
    }
}

@Composable
internal fun DenyReasonDialog(
    otherPendingInOpenCode: Int,
    kind: ApprovalKind = ApprovalKind.Command,
    onDismiss: () -> Unit,
    onConfirm: (String?) -> Unit,
) {
    val colors = KoineTheme.colors
    var reason by rememberSaveable { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.cardSubtle,
        titleContentColor = MaterialTheme.colorScheme.onSurface,
        textContentColor = MaterialTheme.colorScheme.onSurface,
        title = {
            Text(
                stringResource(
                    when (kind) {
                        ApprovalKind.Plan -> R.string.approvals_plan_deny_title
                        ApprovalKind.Question -> R.string.approvals_question_deny_title
                        ApprovalKind.Command -> R.string.approvals_deny_dialog_title
                    },
                ),
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (otherPendingInOpenCode > 0) {
                    WarningBox(
                        title = null,
                        body = pluralStringResource(
                            R.plurals.approvals_opencode_multi_warning,
                            otherPendingInOpenCode,
                            otherPendingInOpenCode,
                        ),
                        isDanger = false,
                    )
                }
                OutlinedTextField(
                    value = reason,
                    onValueChange = { reason = it.take(512) },
                    label = {
                        Text(
                            stringResource(
                                if (kind == ApprovalKind.Plan) {
                                    R.string.approvals_plan_deny_reason_label
                                } else {
                                    R.string.approvals_deny_reason_label
                                },
                            ),
                        )
                    },
                    placeholder = if (kind == ApprovalKind.Command) {
                        { Text(stringResource(R.string.approvals_deny_reason_placeholder)) }
                    } else {
                        null
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("deny_reason_input"),
                    maxLines = 4,
                    shape = RoundedCornerShape(12.dp),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onConfirm(reason.trim().ifEmpty { null }) },
                modifier = Modifier.testTag("deny_confirm_btn"),
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError,
                ),
            ) {
                Text(stringResource(if (kind == ApprovalKind.Command) R.string.approvals_deny_confirm else denyLabel(kind)))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.approvals_cancel))
            }
        },
    )
}

@Composable
private fun ApprovalsEmptyState() {
    val colors = KoineTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(20.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp, vertical = 40.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(56.dp)
                    .clip(CircleShape)
                    .background(colors.onlineSoft),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.CheckCircle,
                    contentDescription = null,
                    tint = colors.online,
                    modifier = Modifier.size(30.dp),
                )
            }
            Text(
                text = stringResource(R.string.approvals_empty_title),
                style = MaterialTheme.typography.titleLarge,
                color = MaterialTheme.colorScheme.onSurface,
            )
            Text(
                text = stringResource(R.string.approvals_empty_body),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.mutedForeground,
                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            )
        }
    }
}

@Composable
private fun ApprovalSkeletonCard() {
    val colors = KoineTheme.colors
    val transition = rememberInfiniteTransition(label = "skeleton")
    val alpha by transition.animateFloat(
        initialValue = 0.45f,
        targetValue = 0.9f,
        animationSpec = infiniteRepeatable(
            animation = tween(900),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "skeleton_alpha",
    )

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(18.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth(0.5f)
                    .height(20.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .background(colors.border.copy(alpha = alpha)),
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(68.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.border.copy(alpha = alpha)),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(48.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(colors.border.copy(alpha = alpha)),
                )
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(48.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(colors.border.copy(alpha = alpha)),
                )
            }
        }
    }
}

private fun LazyListScope.waitingAlertsSection(
    waitingAlerts: List<WaitingAlert>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    nowMs: Long,
    onOpenChat: (ChatTarget.Agent) -> Unit,
) {
    val activeCount = waitingAlerts.count { it.calls }
    if (activeCount > 0) {
        item(key = "waiting_section_header") {
            val colors = KoineTheme.colors
            Text(
                text = stringResource(R.string.waiting_section_title, activeCount),
                style = MaterialTheme.typography.labelLarge,
                color = colors.amberInk,
                modifier = Modifier
                    .padding(start = 4.dp)
                    .testTag("approvals_waiting_header"),
            )
        }
    }
    val ordered = waitingAlerts.filter { it.calls } + waitingAlerts.filterNot { it.calls }
    items(ordered, key = { "waiting_${it.id}" }) { alert ->
        val card = cards[alert.agent]
        val agentName = card?.displayName ?: alert.agent.substringAfter(':', alert.agent)
        val machineLabel = WaitingLogic.resolveMachineLabel(alert.agent, cards, hostLabels, alert.session?.host)
        WaitingAlertCard(
            alert = alert,
            agentDisplayName = agentName,
            machineLabel = machineLabel,
            onOpenChat = { onOpenChat(ChatTarget.Agent(alert.agent)) },
            nowMs = nowMs,
        )
    }
}

internal fun computeRemainingSeconds(expiresAtIso: String, nowEpochMs: Long): Long? {
    val expiryMs = runCatching { Instant.parse(expiresAtIso).toEpochMilli() }.getOrNull() ?: return null
    return max(0L, (expiryMs - nowEpochMs) / 1000L)
}

internal fun formatDuration(totalSeconds: Long): String {
    val mins = totalSeconds / 60
    val secs = totalSeconds % 60
    return if (mins > 0) {
        "%d:%02d".format(mins, secs)
    } else {
        "${secs}s"
    }
}
