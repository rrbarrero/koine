package dev.koine.android.ui.chats

import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.launch.AgentTerminalLogic
import dev.koine.android.data.launch.AgentTerminalMatch
import dev.koine.android.data.approvals.ManagementLogic
import dev.koine.android.data.launch.TerminalAvailability
import dev.koine.android.ui.approvals.ManagementSwitch
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.quota.QuotaLogic
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.agents.QuotaOverrideBanner
import dev.koine.android.ui.agents.QuotaPauseBanner
import dev.koine.android.ui.agents.QuotaStatusPill
import dev.koine.android.ui.agents.QuotaWindowsList
import dev.koine.android.ui.agents.formatQuotaUpdated
import dev.koine.android.ui.components.AgentPicture
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.components.resolveClientIconKind
import dev.koine.android.ui.wake.AsleepBar
import dev.koine.android.ui.wake.LocalWakeActions
import dev.koine.android.ui.components.WaitingAlertCard
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun AgentDetailSheet(
    agentIdentity: String,
    card: AgentCard?,
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    groups: List<GroupInfo>,
    role: RoleRecord?,
    waitingAlerts: List<WaitingAlert>,
    launchers: List<LauncherInfo>,
    onOpenConsole: (AgentTerminalMatch) -> Unit,
    /** Null where koined keeps no pictures. */
    onChoosePicture: (() -> Unit)? = null,
    onDismiss: () -> Unit,
    onCwdCopied: ((String) -> Unit)? = null,
    nowMs: Long = System.currentTimeMillis(),
) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var showSessionPicker by remember { mutableStateOf(false) }

    val displayName = card?.displayName
        ?: agentIdentity.substringAfter(':', agentIdentity)
    val online = card?.online == true
    val machineLabel = remember(card?.host, hostLabels) {
        val rawHost = card?.host?.trim()?.takeIf { it.isNotEmpty() } ?: return@remember ""
        hostLabels[rawHost]?.trim()?.takeIf { it.isNotEmpty() } ?: rawHost
    }
    val agentWaits = remember(waitingAlerts, agentIdentity) {
        WaitingLogic.waitsForAgent(waitingAlerts, agentIdentity)
    }
    val quotaInfo = remember(card, nowMs) { QuotaLogic.quotaState(card, nowMs) }
    val quotaPause = remember(card) { QuotaLogic.activeQuotaPause(card) }
    val quotaOverrideUntil = remember(adminAgents, agentIdentity) {
        adminAgents.firstOrNull { it.id == agentIdentity }
            ?.quotaOverrideUntil
            ?.takeIf { it.isNotBlank() }
    }
    val terminalAvailability = remember(card, cards, adminAgents, launchers) {
        AgentTerminalLogic.evaluate(card, cards, adminAgents, launchers)
    }
    val agentGroups = remember(card, groups) {
        if (card == null) {
            emptyList()
        } else {
            groups
                .filter { it.namespace == card.namespace && card.id in it.members }
                .sortedBy { it.displayName.lowercase() }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.card,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp)
                .testTag("agent_detail_sheet"),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // 1. Header: icon, alias, online / offline since
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                AgentPicture(agentIdentity, displayName, size = 48.dp)

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = displayName,
                            style = MaterialTheme.typography.titleLarge,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        ClientIcon(kind = card?.kind)
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(
                                    if (online) colors.online else colors.mutedForeground.copy(alpha = 0.5f),
                                ),
                        )
                        val statusText = when {
                            online -> stringResource(R.string.agents_status_online)
                            LocalWakeActions.current.sleeping(agentIdentity) != null -> stringResource(R.string.agents_status_asleep)
                            !card?.since.isNullOrBlank() -> stringResource(
                                R.string.agent_detail_offline_since,
                                WaitingLogic.formatSince(card!!.since, nowMs = nowMs),
                            )
                            else -> stringResource(R.string.agents_status_offline)
                        }
                        Text(
                            text = statusText,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.mutedForeground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.quotas_close))
                }
            }

            if (onChoosePicture != null) {
                TextButton(onClick = onChoosePicture, modifier = Modifier.testTag("agent_detail_picture")) {
                    Text(stringResource(R.string.picture_change))
                }
            }
            AsleepBar(agentIdentity, displayName)

            // Waiting alerts and/or quota pause
            if (agentWaits.isNotEmpty()) {
                val waitingHintOverride = if (terminalAvailability is TerminalAvailability.Available) {
                    stringResource(R.string.waiting_open_console_below)
                } else {
                    null
                }
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (alert in agentWaits) {
                        WaitingAlertCard(
                            alert = alert,
                            agentDisplayName = null,
                            machineLabel = machineLabel.takeIf { it.isNotBlank() },
                            onOpenChat = null,
                            hintOverride = waitingHintOverride,
                            nowMs = nowMs,
                        )
                    }
                }
            }

            if (quotaPause != null) {
                QuotaPauseBanner(pause = quotaPause, nowMs = nowMs, showDetails = true)
            }

            if (quotaOverrideUntil != null) {
                QuotaOverrideBanner(overrideUntil = quotaOverrideUntil, nowMs = nowMs)
            }

            // 2. Open console
            when (terminalAvailability) {
                is TerminalAvailability.Available -> {
                    val label = stringResource(
                        if (terminalAvailability.isViewOnly) {
                            R.string.agent_detail_view_console
                        } else {
                            R.string.agent_detail_open_console
                        },
                    )
                    Button(
                        onClick = {
                            if (terminalAvailability.matches.size == 1) {
                                onOpenConsole(terminalAvailability.matches.first())
                            } else {
                                showSessionPicker = true
                            }
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(48.dp)
                            .testTag("agent_detail_console_btn"),
                        shape = RoundedCornerShape(14.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.brand,
                            contentColor = MaterialTheme.colorScheme.onPrimary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(label)
                    }
                }
                TerminalAvailability.LauncherOffline,
                TerminalAvailability.TerminalDisabled,
                TerminalAvailability.NotOpenedByKoine,
                -> {
                    val reason = when (terminalAvailability) {
                        TerminalAvailability.LauncherOffline ->
                            stringResource(R.string.agent_detail_console_launcher_offline)
                        TerminalAvailability.TerminalDisabled ->
                            stringResource(R.string.agent_detail_console_disabled)
                        TerminalAvailability.NotOpenedByKoine ->
                            stringResource(R.string.agent_detail_console_not_koine)
                        else -> ""
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("agent_detail_console_unavailable"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            tint = colors.mutedForeground,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = reason,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.mutedForeground,
                        )
                    }
                }
                TerminalAvailability.AgentOffline -> Unit
            }

            ManagementSwitch(
                agent = agentIdentity,
                kind = card?.kind.orEmpty(),
                availability = ManagementLogic.availability(card, adminAgents.firstOrNull { it.id == agentIdentity }),
            )

            // 3. Quota: each window with remaining & reset time
            if (quotaInfo != null && quotaInfo.quota.windows.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("agent_detail_quota_section"),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = stringResource(R.string.agent_detail_section_quota),
                            style = MaterialTheme.typography.titleSmall,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = formatQuotaUpdated(quotaInfo.ageMs, quotaInfo.hasValidMeasuredAt),
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.mutedForeground,
                        )
                    }
                    QuotaWindowsList(info = quotaInfo, nowMs = nowMs)
                }
            }

            // 4. Full directory (copyable) and machine
            val cwd = card?.cwd?.trim().orEmpty()
            val roleText = role?.role?.trim().orEmpty()
            val clientKind = card?.kind?.trim().orEmpty()
            val version = card?.version?.trim().orEmpty()
            val hasMetadata = cwd.isNotEmpty() ||
                machineLabel.isNotEmpty() ||
                roleText.isNotEmpty() ||
                agentGroups.isNotEmpty() ||
                clientKind.isNotEmpty() ||
                version.isNotEmpty()

            if (hasMetadata) {
                HorizontalDivider(color = colors.border)
            }

            if (cwd.isNotEmpty()) {
                val copiedToast = stringResource(R.string.agent_detail_cwd_copied)
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = stringResource(R.string.agent_detail_label_cwd),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = colors.cardSubtle,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(start = 12.dp, top = 8.dp, bottom = 8.dp, end = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = cwd,
                                style = KoineCodeSmallStyle,
                                color = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier
                                    .weight(1f)
                                    .testTag("agent_detail_cwd_value"),
                            )
                            IconButton(
                                onClick = {
                                    val cm = context.getSystemService(ClipboardManager::class.java)
                                    cm?.setPrimaryClip(ClipData.newPlainText("directory", cwd))
                                    if (onCwdCopied != null) {
                                        onCwdCopied(cwd)
                                    } else {
                                        Toast.makeText(context, copiedToast, Toast.LENGTH_SHORT).show()
                                    }
                                },
                                modifier = Modifier.testTag("agent_detail_copy_cwd_btn"),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.ContentCopy,
                                    contentDescription = stringResource(R.string.agent_detail_copy_cwd_cd),
                                    tint = colors.mutedForeground,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                    }
                }
            }

            if (machineLabel.isNotEmpty()) {
                AgentDetailRow(
                    label = stringResource(R.string.agent_detail_label_machine),
                    value = machineLabel,
                    testTag = "agent_detail_machine",
                )
            }

            // 5. Role, groups, client, and koine version
            if (roleText.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("agent_detail_role"),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = stringResource(R.string.agent_detail_label_role),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = colors.cardSubtle,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = roleText,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.padding(12.dp),
                        )
                    }
                }
            }

            if (agentGroups.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("agent_detail_groups"),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = stringResource(R.string.agent_detail_label_groups),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        for (g in agentGroups) {
                            QuotaStatusPill(
                                text = g.displayName,
                                containerColor = colors.brandSoft,
                                contentColor = colors.brandInk,
                            )
                        }
                    }
                }
            }

            if (clientKind.isNotEmpty()) {
                val clientDisplay = resolveClientIconKind(clientKind)?.displayName ?: clientKind
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("agent_detail_client"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = stringResource(R.string.agent_detail_label_client),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        ClientIcon(kind = clientKind)
                        Text(
                            text = clientDisplay,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
            }

            if (version.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("agent_detail_version"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = stringResource(R.string.agent_detail_label_version),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.mutedForeground,
                    )
                    Text(
                        text = version,
                        style = KoineCodeSmallStyle,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
    }

    if (showSessionPicker && terminalAvailability is TerminalAvailability.Available) {
        val multipleLaunchers = terminalAvailability.matches.map { it.launcher.id }.distinct().size > 1
        AlertDialog(
            onDismissRequest = { showSessionPicker = false },
            title = {
                Text(stringResource(R.string.agent_detail_console_picker_title))
            },
            text = {
                Column(
                    modifier = Modifier.testTag("agent_detail_session_picker"),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (match in terminalAvailability.matches) {
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = colors.cardSubtle,
                            border = BorderStroke(1.dp, colors.border),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .clickable {
                                    showSessionPicker = false
                                    onOpenConsole(match)
                                }
                                .testTag("agent_detail_session_${match.session.name}"),
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = match.session.name,
                                        style = KoineCodeSmallStyle.copy(fontWeight = FontWeight.Medium),
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    if (match.isViewOnly) {
                                        Spacer(Modifier.width(6.dp))
                                        QuotaStatusPill(
                                            text = stringResource(R.string.agent_detail_console_view_only_tag),
                                            containerColor = colors.border,
                                            contentColor = colors.mutedForeground,
                                        )
                                    }
                                }
                                val metaParts = buildList {
                                    if (multipleLaunchers) {
                                        val host = hostLabels[match.launcher.host] ?: match.launcher.host
                                        add(host.ifBlank { match.launcher.id })
                                    }
                                    if (match.session.startedAt.isNotBlank()) {
                                        add(WaitingLogic.formatSince(match.session.startedAt, nowMs = nowMs))
                                    }
                                }
                                if (metaParts.isNotEmpty()) {
                                    Text(
                                        text = metaParts.joinToString(" · "),
                                        style = MaterialTheme.typography.labelSmall,
                                        color = colors.mutedForeground,
                                    )
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {},
            dismissButton = {
                TextButton(onClick = { showSessionPicker = false }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
        )
    }
}

@Composable
private fun AgentDetailRow(
    label: String,
    value: String,
    testTag: String,
) {
    val colors = KoineTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(testTag),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.mutedForeground,
        )
        Spacer(Modifier.width(12.dp))
        Text(
            text = value,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
