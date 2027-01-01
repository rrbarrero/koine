package dev.koine.android.ui.agents

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Badge
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.DataUsage
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.HowToVote
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.quota.QuotaLogic
import dev.koine.android.data.quota.QuotaStateInfo
import dev.koine.android.data.quota.TightestQuotaResult
import dev.koine.android.data.settings.OfflineVisibilityLogic
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.data.waiting.WatchCapability
import dev.koine.android.ui.components.AgentPicture
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.wake.asleepAmong
import dev.koine.android.ui.wake.presenceWord
import dev.koine.android.ui.components.WaitingAlertCard
import dev.koine.android.ui.frequent.FrequentSection
import dev.koine.android.ui.frequent.LocalFrequentActions
import dev.koine.android.ui.proposals.ProposalPlainText
import dev.koine.android.ui.proposals.RoleEditorDialog
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

data class AgentDirectoryEntry(
    val identity: String,
    val displayName: String,
    val kind: String?,
    val machineKey: String,
    val machineLabel: String,
    val cwd: String,
    val version: String?,
    val online: Boolean,
    val enabled: Boolean,
    val pendingApprovalsCount: Int,
    val waitingAlerts: List<WaitingAlert> = emptyList(),
    val watchCapability: WatchCapability? = null,
    val quotaState: QuotaStateInfo? = null,
    val tightestQuota: TightestQuotaResult? = null,
    val quotaPause: QuotaPause? = null,
    val quotaOverrideUntil: String? = null,
)

@Composable
fun AgentsScreen(
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    approvals: List<ApprovalItem>,
    waitingAlerts: List<WaitingAlert> = emptyList(),
    waitingSupported: Boolean = false,
    onRefresh: () -> Unit,
    onOpenChat: (ChatTarget.Agent) -> Unit,
    onOpenApprovals: () -> Unit,
    onOpenQuotas: () -> Unit = {},
    onOpenSessions: () -> Unit = {},
    proposalsSupported: Boolean = false,
    openProposalsCount: Int = 0,
    normsToConfirm: Int = 0,
    rolesByAgent: Map<String, RoleRecord> = emptyMap(),
    savingRoleAgentIds: Set<String> = emptySet(),
    roleSaveErrorMessage: String? = null,
    onOpenProposals: () -> Unit = {},
    onSaveRole: (agentId: String, role: String, notify: Boolean, onSuccess: () -> Unit) -> Unit = { _, _, _, _ -> },
    onClearRoleSaveError: () -> Unit = {},
    showOfflineAgents: Boolean = true,
    onOpenSettings: () -> Unit = {},
    nowMs: Long = System.currentTimeMillis(),
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    var query by rememberSaveable { mutableStateOf("") }
    var selectedQuotaAgentId by remember { mutableStateOf<String?>(null) }
    var selectedRoleAgentId by remember { mutableStateOf<String?>(null) }
    val unassignedLabel = stringResource(R.string.agents_unassigned_machine)

    val activeWaiting = remember(waitingAlerts) { WaitingLogic.activeWaitingAlerts(waitingAlerts) }
    val entries = remember(cards, adminAgents, hostLabels, approvals, activeWaiting, unassignedLabel, nowMs) {
        buildAgentEntries(cards, adminAgents, hostLabels, approvals, unassignedLabel, nowMs, activeWaiting)
    }

    val asleep = asleepAmong(cards.keys)
    val filtered = remember(entries, query, showOfflineAgents, asleep) {
        val q = query.trim().lowercase()
        val searching = q.isNotEmpty()
        entries.filter { e ->
            OfflineVisibilityLogic.shouldShowAgent(
                online = e.online,
                pendingApprovalsCount = e.pendingApprovalsCount,
                showOfflineAgents = showOfflineAgents || e.identity in asleep,
                hasSearchQuery = searching,
                hasWaitingAlert = e.waitingAlerts.isNotEmpty(),
            ) &&
                (
                    !searching ||
                        e.displayName.lowercase().contains(q) ||
                        e.machineLabel.lowercase().contains(q) ||
                        (e.kind?.lowercase()?.contains(q) == true) ||
                        e.cwd.lowercase().contains(q)
                    )
        }
    }
    val emptyBecauseAllOffline = OfflineVisibilityLogic.isEmptyBecauseAllOffline(
        totalCount = entries.size,
        visibleCount = filtered.size,
        showOfflineAgents = showOfflineAgents,
        hasSearchQuery = query.trim().isNotEmpty(),
    )

    val groupedByMachine = remember(filtered) {
        filtered
            .groupBy { it.machineLabel }
            .entries
            .sortedWith(
                compareByDescending<Map.Entry<String, List<AgentDirectoryEntry>>> { entry ->
                    entry.value.any { it.pendingApprovalsCount > 0 }
                }.thenByDescending { entry ->
                    entry.value.any { it.online }
                }.thenBy { it.key.lowercase() },
            )
    }

    val hasFrequent = LocalFrequentActions.current.state.sessions?.let { it.counting || it.spots.isNotEmpty() } == true

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "agents_header") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.agents_title),
                    style = MaterialTheme.typography.headlineMedium,
                    color = MaterialTheme.colorScheme.onBackground,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    FilledTonalButton(
                        onClick = onOpenSessions,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = colors.brandSoft,
                            contentColor = colors.brandInk,
                        ),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(4.dp))
                        Text(
                            text = stringResource(R.string.agents_sessions_button),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                    FilledTonalButton(
                        onClick = onOpenQuotas,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = colors.brandSoft,
                            contentColor = colors.brandInk,
                        ),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.DataUsage,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(4.dp))
                        Text(
                            text = stringResource(R.string.agents_quotas_button),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                    IconButton(onClick = onRefresh) {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = stringResource(R.string.chats_refresh_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                }
            }
        }

        if (proposalsSupported) {
            item(key = "agents_proposals_entry") {
                ProposalsEntryCard(
                    openCount = openProposalsCount,
                    normsToConfirm = normsToConfirm,
                    onClick = onOpenProposals,
                )
            }
        }

        if (query.isBlank() && hasFrequent) {
            item(key = "agents_frequent") { FrequentSection(hostLabels, nowMs) }
        }

        item(key = "agents_filters") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    modifier = Modifier.fillMaxWidth(),
                    placeholder = { Text(stringResource(R.string.agents_search_placeholder)) },
                    singleLine = true,
                    shape = RoundedCornerShape(14.dp),
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Search,
                            contentDescription = null,
                            tint = colors.mutedForeground,
                        )
                    },
                    trailingIcon = {
                        if (query.isNotEmpty()) {
                            IconButton(onClick = { query = "" }) {
                                Icon(
                                    imageVector = Icons.Outlined.Close,
                                    contentDescription = null,
                                    tint = colors.mutedForeground,
                                )
                            }
                        }
                    },
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                    ),
                )
            }
        }

        if (groupedByMachine.isEmpty()) {
            item(key = "agents_empty") {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(20.dp),
                    color = colors.card,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 24.dp, vertical = 36.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(52.dp)
                                .clip(CircleShape)
                                .background(colors.brandSoft),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Devices,
                                contentDescription = null,
                                tint = colors.brandInk,
                                modifier = Modifier.size(26.dp),
                            )
                        }
                        Text(
                            text = stringResource(
                                if (emptyBecauseAllOffline) R.string.offline_hidden_empty_title
                                else R.string.agents_empty_title,
                            ),
                            style = MaterialTheme.typography.titleLarge,
                            textAlign = TextAlign.Center,
                        )
                        Text(
                            text = stringResource(
                                if (emptyBecauseAllOffline) R.string.offline_hidden_empty_agents_body
                                else R.string.agents_empty_body,
                            ),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.mutedForeground,
                            textAlign = TextAlign.Center,
                        )
                        if (emptyBecauseAllOffline) {
                            OutlinedButton(
                                onClick = onOpenSettings,
                                shape = RoundedCornerShape(12.dp),
                            ) {
                                Text(stringResource(R.string.offline_hidden_open_settings))
                            }
                        }
                    }
                }
            }
        } else {
            for ((machineLabel, machineAgents) in groupedByMachine) {
                item(key = "machine_$machineLabel") {
                    val onlineCount = machineAgents.count { it.online }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 4.dp, top = 8.dp, bottom = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Computer,
                            contentDescription = null,
                            tint = colors.mutedForeground,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = machineLabel,
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.mutedForeground,
                        )
                        Text(
                            text = "· $onlineCount/${machineAgents.size}",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.mutedForeground,
                        )
                    }
                }

                items(machineAgents, key = { it.identity }) { entry ->
                    AgentDirectoryCard(
                        entry = entry,
                        nowMs = nowMs,
                        proposalsSupported = proposalsSupported,
                        waitingSupported = waitingSupported,
                        roleRecord = rolesByAgent[entry.identity],
                        onOpenChat = { onOpenChat(ChatTarget.Agent(entry.identity)) },
                        onOpenRole = {
                            onClearRoleSaveError()
                            selectedRoleAgentId = entry.identity
                        },
                        onOpenApprovals = onOpenApprovals,
                        onOpenQuotaDetail = {
                            if (entry.quotaState != null || entry.quotaPause != null) {
                                selectedQuotaAgentId = entry.identity
                            }
                        },
                    )
                }
            }
        }

        item(key = "agents_bottom_spacer") {
            Spacer(Modifier.height(12.dp))
        }
    }

    val quotaAgentId = selectedQuotaAgentId
    if (quotaAgentId != null) {
        val entry = entries.find { it.identity == quotaAgentId }
        QuotaDetailSheet(
            displayName = entry?.displayName ?: quotaAgentId.substringAfter(':', quotaAgentId),
            identity = quotaAgentId,
            machineLabel = entry?.machineLabel.orEmpty(),
            card = cards[quotaAgentId],
            overrideUntil = entry?.quotaOverrideUntil,
            onDismiss = { selectedQuotaAgentId = null },
            nowMs = nowMs,
        )
    }

    val roleAgentId = selectedRoleAgentId
    if (roleAgentId != null) {
        val entry = entries.find { it.identity == roleAgentId }
        val displayName = entry?.displayName ?: roleAgentId.substringAfter(':', roleAgentId)
        RoleEditorDialog(
            agentIdentity = roleAgentId,
            agentDisplayName = displayName,
            currentRole = rolesByAgent[roleAgentId],
            isSaving = roleAgentId in savingRoleAgentIds,
            errorMessage = roleSaveErrorMessage,
            onDismiss = {
                selectedRoleAgentId = null
                onClearRoleSaveError()
            },
            onSave = { role, notify ->
                onSaveRole(roleAgentId, role, notify) {
                    selectedRoleAgentId = null
                }
            },
        )
    }
}

@Composable
private fun ProposalsEntryCard(
    openCount: Int,
    normsToConfirm: Int,
    onClick: () -> Unit,
) {
    val colors = KoineTheme.colors
    val norms = if (normsToConfirm > 0) stringResource(R.string.norms_review_title, normsToConfirm) else null
    val waiting = openCount > 0 || norms != null
    val proposals = when (openCount) {
        0 -> if (norms != null) null else stringResource(R.string.proposals_entry_none)
        1 -> stringResource(R.string.proposals_entry_open_one)
        else -> stringResource(R.string.proposals_entry_open_many, openCount)
    }
    val subtitle = listOfNotNull(proposals, norms).joinToString(" · ")
    val entryCd = stringResource(R.string.proposals_entry_cd)
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("agents_proposals_entry")
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .semantics { contentDescription = "$entryCd: $subtitle" },
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = if (waiting) colors.amberBorder else colors.border,
        ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(38.dp)
                    .clip(RoundedCornerShape(11.dp))
                    .background(if (waiting) colors.amberSoft else colors.brandSoft),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.HowToVote,
                    contentDescription = null,
                    tint = if (waiting) colors.amberInk else colors.brandInk,
                    modifier = Modifier.size(20.dp),
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = stringResource(R.string.proposals_entry_title),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (waiting) colors.amberInk else colors.mutedForeground,
                )
            }
            if (openCount > 0) {
                Surface(
                    shape = CircleShape,
                    color = colors.amber,
                ) {
                    Text(
                        text = if (openCount > 99) "99+" else openCount.toString(),
                        style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                        color = androidx.compose.ui.graphics.Color(0xFF451A03),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            }
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.mutedForeground,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun AgentDirectoryCard(
    entry: AgentDirectoryEntry,
    nowMs: Long,
    proposalsSupported: Boolean,
    waitingSupported: Boolean,
    roleRecord: RoleRecord?,
    onOpenChat: () -> Unit,
    onOpenRole: () -> Unit,
    onOpenApprovals: () -> Unit,
    onOpenQuotaDetail: () -> Unit,
) {
    val colors = KoineTheme.colors
    val hasQuotaDetail = entry.quotaState != null || entry.quotaPause != null
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .then(
                if (hasQuotaDetail) {
                    Modifier.clickable(onClick = onOpenQuotaDetail)
                } else {
                    Modifier
                },
            ),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = when {
                entry.quotaPause != null -> colors.dangerBorder
                entry.pendingApprovalsCount > 0 || entry.waitingAlerts.isNotEmpty() -> colors.amberBorder
                else -> colors.border
            },
        ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                AgentPicture(entry.identity, entry.displayName, size = 36.dp, modifier = Modifier.padding(end = 10.dp))
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = entry.displayName,
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (!entry.kind.isNullOrBlank()) {
                            ClientIcon(kind = entry.kind)
                        }
                    }

                    // Explicit status indicator (never color alone)
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        val statusColor = when {
                            !entry.enabled -> colors.danger
                            entry.online -> colors.online
                            else -> colors.mutedForeground.copy(alpha = 0.55f)
                        }
                        val statusLabel = when {
                            !entry.enabled -> stringResource(R.string.agents_status_disabled)
                            entry.online -> stringResource(R.string.agents_status_online)
                            else -> presenceWord(entry.identity, online = false)
                        }
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(statusColor),
                        )
                        Text(
                            text = statusLabel,
                            style = MaterialTheme.typography.labelMedium,
                            color = if (entry.online) colors.onlineInk else colors.mutedForeground,
                        )
                        if (!entry.version.isNullOrBlank()) {
                            Text(
                                text = "· ${entry.version.substringBefore(' ')}",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.mutedForeground,
                            )
                        }
                    }
                }

                Spacer(Modifier.width(8.dp))

                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (proposalsSupported) {
                        val roleCd = stringResource(R.string.roles_button_cd, entry.displayName)
                        OutlinedButton(
                            onClick = onOpenRole,
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(1.dp, colors.border),
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                            modifier = Modifier
                                .testTag("agent_role_btn_${entry.identity}")
                                .semantics { contentDescription = roleCd },
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Badge,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(4.dp))
                            Text(
                                text = stringResource(R.string.roles_button),
                                style = MaterialTheme.typography.labelMedium,
                            )
                        }
                    }

                    OutlinedButton(
                        onClick = onOpenChat,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(1.dp, colors.border),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ChatBubbleOutline,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = stringResource(R.string.agents_open_chat),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }

            if (proposalsSupported && roleRecord != null && roleRecord.role.isNotBlank()) {
                Surface(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(onClick = onOpenRole),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.cardSubtle,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    ProposalPlainText(
                        text = roleRecord.role,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
            }

            if (entry.cwd.isNotBlank()) {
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
                        text = entry.cwd,
                        style = KoineCodeSmallStyle,
                        color = colors.mutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (entry.quotaPause != null) {
                QuotaPauseBanner(pause = entry.quotaPause, nowMs = nowMs, showDetails = false)
            }

            if (!entry.quotaOverrideUntil.isNullOrBlank()) {
                QuotaOverrideBanner(overrideUntil = entry.quotaOverrideUntil, nowMs = nowMs)
            }

            if (entry.quotaState != null && entry.tightestQuota != null && !entry.quotaState.veryOld) {
                AgentQuotaCompactStrip(
                    state = entry.quotaState,
                    tightest = entry.tightestQuota,
                    nowMs = nowMs,
                )
            }

            if (entry.waitingAlerts.isNotEmpty()) {
                val machine = entry.machineLabel.takeIf { entry.machineKey.isNotBlank() }
                entry.waitingAlerts.forEach { alert ->
                    WaitingAlertCard(
                        alert = alert,
                        agentDisplayName = entry.displayName,
                        machineLabel = machine,
                        onOpenChat = onOpenChat,
                        nowMs = nowMs,
                    )
                }
            }

            if (waitingSupported && entry.online && entry.watchCapability == WatchCapability.OlderBridge) {
                Text(
                    text = stringResource(R.string.waiting_watch_older_bridge),
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.mutedForeground,
                )
            }

            if (entry.pendingApprovalsCount > 0) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSoft,
                    border = BorderStroke(1.dp, colors.amberBorder),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(onClick = onOpenApprovals),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(colors.amber),
                        )
                        Text(
                            text = stringResource(R.string.agents_waiting_approval),
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.amberInk,
                        )
                    }
                }
            }
        }
    }
}

internal fun buildAgentEntries(
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    approvals: List<ApprovalItem>,
    unassignedLabel: String,
    nowMs: Long = System.currentTimeMillis(),
    waitingAlerts: List<WaitingAlert> = emptyList(),
): List<AgentDirectoryEntry> {
    val approvalsByAgent = approvals.groupingBy { it.agent }.eachCount()
    val waitingByAgent = waitingAlerts.groupBy { it.agent }
    val adminById = adminAgents.associateBy { it.id }
    val allIds = (cards.keys + adminById.keys + waitingByAgent.keys).distinct()

    return allIds.mapNotNull { identity ->
        val card = cards[identity]
        if (card != null && !ChatLogic.isChatCapableAgent(card.kind)) return@mapNotNull null
        val admin = adminById[identity]
        val displayName = card?.displayName
            ?: admin?.agentId?.takeIf { it.isNotBlank() }
            ?: identity.substringAfter(':', identity)
        val rawHost = card?.host?.takeIf { it.isNotBlank() }
            ?: admin?.machine?.takeIf { it.isNotBlank() }
            ?: ""
        val machineLabel = if (rawHost.isNotBlank()) {
            hostLabels[rawHost]?.takeIf { it.isNotBlank() } ?: rawHost
        } else {
            unassignedLabel
        }
        val quotaState = QuotaLogic.quotaState(card, nowMs)
        val tightest = quotaState?.let { QuotaLogic.tightestQuota(it, nowMs) }
        AgentDirectoryEntry(
            identity = identity,
            displayName = displayName,
            kind = card?.kind,
            machineKey = rawHost,
            machineLabel = machineLabel,
            cwd = card?.cwd.orEmpty(),
            version = card?.version,
            online = card?.online == true,
            enabled = admin?.enabled ?: true,
            pendingApprovalsCount = approvalsByAgent[identity] ?: 0,
            waitingAlerts = waitingByAgent[identity].orEmpty(),
            watchCapability = if (card != null) WaitingLogic.watchCapability(card) else null,
            quotaState = quotaState,
            tightestQuota = tightest,
            quotaPause = QuotaLogic.activeQuotaPause(card),
            quotaOverrideUntil = QuotaLogic.activeQuotaOverrideUntil(admin, nowMs),
        )
    }.sortedWith(
        compareByDescending<AgentDirectoryEntry> { it.pendingApprovalsCount > 0 || it.waitingAlerts.isNotEmpty() }
            .thenByDescending { it.online }
            .thenBy { it.displayName.lowercase() },
    )
}
