package dev.koine.android.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.HourglassTop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.proposals.ProposalPlainText
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun waitingReasonText(
    alert: WaitingAlert,
    machineLabel: String? = null,
    nowMs: Long = System.currentTimeMillis(),
): String {
    val since = WaitingLogic.formatSince(alert.since, nowMs = nowMs)
    if (alert.kind == "stopped") {
        return if (machineLabel.isNullOrBlank()) {
            stringResource(R.string.waiting_reason_stopped_unknown, since)
        } else {
            stringResource(R.string.waiting_reason_stopped, machineLabel, since)
        }
    }
    if (alert.quiet && alert.kind == "unread") {
        val count = alert.count.coerceAtLeast(1)
        return pluralStringResource(R.plurals.waiting_reason_unread_quiet, count, count)
    }
    if (alert.quiet) {
        return stringResource(R.string.waiting_reason_quiet, since)
    }
    if (alert.approved) {
        return stringResource(R.string.waiting_reason_approved, since)
    }
    return when (alert.kind) {
        "unread" -> {
            val count = alert.count.coerceAtLeast(1)
            if (count == 1) {
                stringResource(R.string.waiting_reason_unread_one, since)
            } else {
                stringResource(R.string.waiting_reason_unread_many, count, since)
            }
        }
        "terminal" -> stringResource(R.string.waiting_reason_terminal, since)
        else -> stringResource(R.string.waiting_reason_generic, since)
    }
}

@Composable
fun WaitingAlertCard(
    alert: WaitingAlert,
    agentDisplayName: String?,
    machineLabel: String?,
    onOpenChat: (() -> Unit)? = null,
    hintOverride: String? = null,
    nowMs: Long = System.currentTimeMillis(),
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val isQuiet = !alert.calls
    val stopped = alert.kind == "stopped"
    val actions = LocalWaitingActions.current
    val busy = alert.id in actions.busyIds
    val openTerminal = actions.terminalOf(alert)
    val closeSession = actions.onCloseSession?.takeIf { stopped && alert.session != null }
    val hide = actions.onHide?.takeIf { alert.calls }
    var confirmClose by rememberSaveable(alert.id) { mutableStateOf(false) }
    if (confirmClose && closeSession != null) {
        AlertDialog(
            onDismissRequest = { confirmClose = false },
            title = { Text(stringResource(R.string.waiting_close_title)) },
            text = { Text(stringResource(R.string.waiting_close_body)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClose = false
                        closeSession(alert)
                    },
                    modifier = Modifier.testTag("waiting_close_confirm"),
                ) { Text(stringResource(R.string.waiting_close_session), color = colors.dangerInk) }
            },
            dismissButton = {
                TextButton(onClick = { confirmClose = false }) { Text(stringResource(R.string.action_cancel)) }
            },
        )
    }
    val cardBg = if (isQuiet) colors.cardSubtle else colors.amberSoft
    val cardBorder = if (isQuiet) colors.border else colors.amberBorder
    val cardInk = if (isQuiet) colors.mutedForeground else colors.amberInk
    val badgeLabel = stringResource(
        when {
            stopped -> R.string.waiting_stopped_badge_label
            isQuiet -> R.string.waiting_quiet_badge_label
            else -> R.string.waiting_badge_label
        },
    )
    val reason = waitingReasonText(alert, machineLabel, nowMs)
    val machineHint = hintOverride ?: if (!machineLabel.isNullOrBlank()) {
        stringResource(R.string.waiting_check_machine, machineLabel)
    } else {
        stringResource(R.string.waiting_check_machine_unknown)
    }
    val cdText = if (!agentDisplayName.isNullOrBlank() && onOpenChat != null) {
        stringResource(R.string.waiting_badge_cd, agentDisplayName)
    } else {
        null
    }

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .testTag("waiting_alert_${alert.id}")
            .clip(RoundedCornerShape(14.dp))
            .then(if (onOpenChat != null) Modifier.clickable(onClick = onOpenChat) else Modifier)
            .then(if (cdText != null) Modifier.semantics { contentDescription = cdText } else Modifier),
        shape = RoundedCornerShape(14.dp),
        color = cardBg,
        border = BorderStroke(1.dp, cardBorder),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.HourglassTop,
                        contentDescription = null,
                        tint = cardInk,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = if (!agentDisplayName.isNullOrBlank()) {
                            "$agentDisplayName · $badgeLabel"
                        } else {
                            badgeLabel
                        },
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = cardInk,
                    )
                }
                if (onOpenChat != null) {
                    OutlinedButton(
                        onClick = onOpenChat,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, cardBorder),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                        modifier = Modifier.testTag("waiting_open_chat_${alert.id}"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ChatBubbleOutline,
                            contentDescription = null,
                            tint = cardInk,
                            modifier = Modifier.size(14.dp),
                        )
                        Spacer(Modifier.width(4.dp))
                        Text(
                            text = stringResource(R.string.waiting_open_chat),
                            style = MaterialTheme.typography.labelSmall,
                            color = cardInk,
                        )
                    }
                }
            }

            Text(
                text = reason,
                style = MaterialTheme.typography.bodySmall,
                color = cardInk,
            )

            val detail = alert.command?.takeIf { it.isNotBlank() } ?: alert.tool?.takeIf { it.isNotBlank() }
            if (detail != null) {
                ProposalPlainText(
                    text = detail,
                    style = KoineCodeSmallStyle,
                )
            }

            if (!stopped && openTerminal == null) {
                Text(
                    text = machineHint,
                    style = MaterialTheme.typography.labelSmall,
                    color = cardInk.copy(alpha = 0.85f),
                )
            }

            if (openTerminal != null || closeSession != null || hide != null) {
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (closeSession != null) {
                        OutlinedButton(
                            onClick = { confirmClose = true },
                            enabled = !busy,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, cardBorder),
                            modifier = Modifier.testTag("waiting_close_${alert.id}"),
                        ) { Text(stringResource(R.string.waiting_close_session), color = cardInk) }
                    }
                    if (openTerminal != null) {
                        OutlinedButton(
                            onClick = openTerminal,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, cardBorder),
                            modifier = Modifier.testTag("waiting_terminal_${alert.id}"),
                        ) { Text(stringResource(R.string.waiting_open_terminal), color = cardInk) }
                    }
                    if (hide != null) {
                        TextButton(
                            onClick = { hide(alert) },
                            enabled = !busy,
                            modifier = Modifier.testTag("waiting_hide_${alert.id}"),
                        ) { Text(stringResource(R.string.waiting_hide), color = cardInk) }
                    }
                }
            }
        }
    }
}

@Composable
fun ChatWaitingAlertsBar(
    alerts: List<WaitingAlert>,
    machineLabel: String?,
    hasConsoleAvailable: Boolean = false,
    nowMs: Long = System.currentTimeMillis(),
    modifier: Modifier = Modifier,
) {
    if (alerts.isEmpty()) return
    val hintOverride = if (hasConsoleAvailable) {
        stringResource(R.string.waiting_tap_header_for_console)
    } else {
        null
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        alerts.forEach { alert ->
            WaitingAlertCard(
                alert = alert,
                agentDisplayName = null,
                machineLabel = machineLabel ?: alert.session?.host,
                onOpenChat = null,
                hintOverride = hintOverride,
                nowMs = nowMs,
            )
        }
    }
}
