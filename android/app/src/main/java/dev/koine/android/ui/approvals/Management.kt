package dev.koine.android.ui.approvals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalPolicy
import dev.koine.android.data.approvals.ManagementAvailability
import dev.koine.android.data.approvals.ManagementLogic
import dev.koine.android.data.approvals.UnseenRequests
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.components.koineSwitchColors
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

data class ManagementState(
    val agent: String = "",
    /** As koined last said it; null until it does. */
    val policy: ApprovalPolicy? = null,
    val saving: Boolean = false,
    val error: String? = null,
)

data class ManagementActions(
    val state: ManagementState = ManagementState(),
    val approvals: List<ApprovalItem> = emptyList(),
    val unseen: List<UnseenRequests> = emptyList(),
    val onSet: (agent: String, managed: Boolean) -> Unit = { _, _ -> },
    val onRetry: (agent: String) -> Unit = {},
    /** To the switch of that agent. */
    val onOpen: (agent: String) -> Unit = {},
    val onLeaveUnseen: (agent: String) -> Unit = {},
)

val LocalManagementActions = staticCompositionLocalOf { ManagementActions() }

/** "Approve from koine", for the whole agent. It moves only once koined has confirmed it. */
@Composable
fun ManagementSwitch(agent: String, kind: String, availability: ManagementAvailability, modifier: Modifier = Modifier) {
    if (availability == ManagementAvailability.Hidden) return
    val actions = LocalManagementActions.current
    val colors = KoineTheme.colors
    val state = actions.state.takeIf { it.agent == agent } ?: ManagementState(agent)
    val policy = state.policy
    var asking by remember(agent) { mutableStateOf<Boolean?>(null) }
    val missing = availability == ManagementAvailability.ClaudeNeedsHook
    val enabled = policy != null && !state.saving && !missing
    val on = policy?.managed == true && !missing

    fun change(to: Boolean) {
        if (policy == null) return
        if (ManagementLogic.warning(agent, policy, to, actions.approvals).needed) asking = to else actions.onSet(agent, to)
    }

    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.cardSubtle,
        border = BorderStroke(1.dp, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = ::change)
                    .testTag("management_switch"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(stringResource(R.string.management_title), style = MaterialTheme.typography.titleSmall)
                    Text(
                        text = stringResource(
                            when {
                                missing -> R.string.management_claude_missing
                                state.saving -> R.string.management_saving
                                policy == null && state.error != null -> R.string.management_unknown
                                policy == null -> R.string.management_loading
                                kind == "claude" -> if (on) R.string.management_claude_on else R.string.management_claude_off
                                else -> if (on) R.string.management_on else R.string.management_off
                            },
                        ),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                Switch(checked = on, onCheckedChange = null, enabled = enabled, colors = koineSwitchColors())
            }
            if (missing) {
                SelectionContainer { Text("koine configure claude --approvals-hook", style = KoineCodeSmallStyle) }
            }
            val own = policy?.conversations?.size ?: 0
            if (own > 0 && !missing) {
                Text(
                    pluralStringResource(R.plurals.management_own, own, own),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.amberInk,
                )
            }
            if (state.error != null) {
                Text(
                    state.error,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
                if (policy == null) {
                    TextButton(onClick = { actions.onRetry(agent) }) { Text(stringResource(R.string.action_retry)) }
                }
            }
        }
    }

    val to = asking
    if (to != null && policy != null) {
        val warning = ManagementLogic.warning(agent, policy, to, actions.approvals)
        AlertDialog(
            onDismissRequest = { asking = null },
            title = { Text(stringResource(if (to) R.string.management_ask_on else R.string.management_ask_off)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (warning.pending > 0) {
                        Text(pluralStringResource(R.plurals.management_pending, warning.pending, warning.pending))
                    }
                    if (warning.conversations > 0) {
                        Text(pluralStringResource(R.plurals.management_own_lost, warning.conversations, warning.conversations))
                    }
                    if (!warning.needed) Text(stringResource(R.string.management_no_longer))
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        asking = null
                        actions.onSet(agent, to)
                    },
                    modifier = Modifier.testTag("management_confirm"),
                ) { Text(stringResource(if (to) R.string.management_turn_on else R.string.management_turn_off)) }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

/** An agent whose requests do not reach the operator, and where to change it. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun UnseenCard(unseen: UnseenRequests, agentName: String, modifier: Modifier = Modifier) {
    val actions = LocalManagementActions.current
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
        modifier = modifier.fillMaxWidth().testTag("unseen_${unseen.agent}"),
    ) {
        Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp)) {
            Text(stringResource(R.string.unseen_title, agentName), style = MaterialTheme.typography.titleSmall)
            Text(
                pluralStringResource(R.plurals.unseen_body, unseen.count, unseen.count, WaitingLogic.formatSince(unseen.first)),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )
            FlowRow {
                TextButton(onClick = { actions.onOpen(unseen.agent) }, modifier = Modifier.testTag("unseen_open_${unseen.agent}")) {
                    Text(stringResource(R.string.unseen_open))
                }
                TextButton(onClick = { actions.onLeaveUnseen(unseen.agent) }) { Text(stringResource(R.string.unseen_leave)) }
            }
        }
    }
}
