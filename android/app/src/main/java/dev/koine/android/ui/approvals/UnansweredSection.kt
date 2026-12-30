package dev.koine.android.ui.approvals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.North
import androidx.compose.material.icons.outlined.Replay
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.proposals.ProposalPlainText
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

internal fun LazyListScope.unansweredConfirmationsSection(
    items: List<UnansweredConfirmation>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    retryingIds: Set<String>,
    dismissingIds: Set<String>,
    errorMessage: String?,
    nowMs: Long,
    onDismissError: () -> Unit,
    onRetry: (UnansweredConfirmation) -> Unit,
    onJumpToApproval: (approvalId: String) -> Unit,
    onRequestDismiss: (UnansweredConfirmation) -> Unit,
) {
    item(key = "unanswered_section_header") {
        val colors = KoineTheme.colors
        Text(
            text = stringResource(R.string.unanswered_section_title, items.size),
            style = MaterialTheme.typography.labelLarge,
            color = colors.mutedForeground,
            modifier = Modifier
                .padding(start = 4.dp, top = 4.dp)
                .testTag("approvals_unanswered_header"),
        )
    }

    if (!errorMessage.isNullOrBlank()) {
        item(key = "unanswered_error_banner") {
            val colors = KoineTheme.colors
            Surface(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("unanswered_error_banner"),
                shape = RoundedCornerShape(12.dp),
                color = colors.dangerSoft,
                border = BorderStroke(1.dp, colors.dangerBorder),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.dangerInk,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = onDismissError, modifier = Modifier.size(28.dp)) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.action_close),
                            tint = colors.dangerInk,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }
    }

    items(items, key = { "unanswered_${it.id}" }) { item ->
        UnansweredConfirmationCard(
            item = item,
            agentDisplayName = cards[item.agent]?.displayName ?: item.agent.substringAfter(':', item.agent),
            machineLabel = item.host.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it },
            isRetrying = item.id in retryingIds,
            isDismissing = item.id in dismissingIds,
            nowMs = nowMs,
            onRetry = { onRetry(item) },
            onJumpToApproval = { againId -> onJumpToApproval(againId) },
            onRequestDismiss = { onRequestDismiss(item) },
        )
    }
}

@Composable
private fun UnansweredConfirmationCard(
    item: UnansweredConfirmation,
    agentDisplayName: String,
    machineLabel: String?,
    isRetrying: Boolean,
    isDismissing: Boolean,
    nowMs: Long,
    onRetry: () -> Unit,
    onJumpToApproval: (String) -> Unit,
    onRequestDismiss: () -> Unit,
) {
    val colors = KoineTheme.colors
    val busy = isRetrying || isDismissing
    val whenLabel = WaitingLogic.formatSince(item.at, nowMs = nowMs)
    val commandOrGroup = item.command.takeIf { it.isNotBlank() } ?: item.group.takeIf { it.isNotBlank() }

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("unanswered_card_${item.id}"),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            // Header: agent, when, and strict not_run badge
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.Top,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = agentDisplayName,
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (whenLabel.isNotEmpty()) {
                        Text(
                            text = whenLabel,
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.mutedForeground,
                        )
                    }
                }
                Spacer(Modifier.width(8.dp))
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = if (item.notRun) colors.cardSubtle else colors.amberSoft,
                    border = BorderStroke(1.dp, if (item.notRun) colors.border else colors.amberBorder),
                ) {
                    Text(
                        text = stringResource(
                            if (item.notRun) R.string.unanswered_not_run_true else R.string.unanswered_not_run_false,
                        ),
                        style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
                        color = if (item.notRun) colors.mutedForeground else colors.amberInk,
                        modifier = Modifier
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                            .testTag("unanswered_not_run_${item.id}"),
                    )
                }
            }

            // Tool + command (or group if command empty)
            if (item.tool.isNotBlank()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Terminal,
                        contentDescription = null,
                        tint = colors.mutedForeground,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = item.tool,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }

            if (commandOrGroup != null) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.cardSubtle,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    ProposalPlainText(
                        text = commandOrGroup,
                        style = KoineCodeSmallStyle,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }

            // Folder and machine metadata
            if (item.cwd.isNotBlank() || !machineLabel.isNullOrBlank()) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (item.cwd.isNotBlank()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Folder,
                                contentDescription = null,
                                tint = colors.mutedForeground,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = item.cwd,
                                style = KoineCodeSmallStyle,
                                color = colors.mutedForeground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (!machineLabel.isNullOrBlank()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Computer,
                                contentDescription = null,
                                tint = colors.mutedForeground,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = machineLabel,
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.mutedForeground,
                            )
                        }
                    }
                }
            }

            // Primary action: either Jump to new request (`again`), or Ask it to try again (`/retry`)
            val againId = item.again?.takeIf { it.isNotBlank() }
            if (againId != null) {
                Button(
                    onClick = { onJumpToApproval(againId) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("unanswered_again_${item.id}"),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.North,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.unanswered_see_new_request))
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Button(
                        onClick = onRetry,
                        enabled = !busy,
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("unanswered_retry_${item.id}"),
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                    ) {
                        if (isRetrying) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = MaterialTheme.colorScheme.onPrimary,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.Replay,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(R.string.unanswered_retry_button))
                        }
                    }
                    Text(
                        text = stringResource(R.string.unanswered_retry_note),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                    )
                    val retriedAt = item.retriedAt?.takeIf { it.isNotBlank() }
                    if (retriedAt != null) {
                        val retriedStr = WaitingLogic.formatSince(retriedAt, nowMs = nowMs)
                        Text(
                            text = stringResource(R.string.unanswered_retried_at, retriedStr),
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
                            color = colors.brandInk,
                            modifier = Modifier.testTag("unanswered_retried_${item.id}"),
                        )
                    }
                }
            }

            // Separated secondary Dismiss action
            HorizontalDivider(color = colors.border)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                OutlinedButton(
                    onClick = onRequestDismiss,
                    enabled = !busy,
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                    modifier = Modifier.testTag("unanswered_dismiss_${item.id}"),
                ) {
                    Text(
                        text = stringResource(R.string.unanswered_dismiss_button),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                }
            }
        }
    }
}

@Composable
internal fun DismissUnansweredConfirmDialog(
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = KoineTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = stringResource(R.string.unanswered_dismiss_confirm_title),
                style = MaterialTheme.typography.titleLarge,
            )
        },
        text = {
            Text(
                text = stringResource(R.string.unanswered_dismiss_confirm_body),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.mutedForeground,
            )
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                modifier = Modifier.testTag("unanswered_dismiss_confirm"),
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
            ) {
                Text(stringResource(R.string.unanswered_dismiss_button))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_cancel))
            }
        },
    )
}
