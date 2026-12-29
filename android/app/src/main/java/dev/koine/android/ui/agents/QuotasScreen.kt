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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DataUsage
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.quota.QuotaLogic
import dev.koine.android.data.quota.QuotaOverviewEntry
import dev.koine.android.data.settings.OfflineVisibilityLogic
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun QuotasScreen(
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
    approvals: List<ApprovalItem> = emptyList(),
    showOfflineAgents: Boolean = true,
    onOpenSettings: () -> Unit = {},
    nowMs: Long = System.currentTimeMillis(),
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val unassignedLabel = stringResource(R.string.agents_unassigned_machine)
    var selectedIdentity by remember { mutableStateOf<String?>(null) }
    var query by rememberSaveable { mutableStateOf("") }

    val entries = remember(cards, adminAgents, hostLabels, unassignedLabel, nowMs) {
        QuotaLogic.buildQuotaOverviewEntries(
            cards = cards,
            adminAgents = adminAgents,
            hostLabels = hostLabels,
            unassignedLabel = unassignedLabel,
            nowMs = nowMs,
        )
    }
    val pendingCounts = remember(approvals) {
        approvals.groupingBy { it.agent }.eachCount()
    }
    val filteredEntries = remember(entries, pendingCounts, query, showOfflineAgents) {
        val q = query.trim().lowercase()
        val searching = q.isNotEmpty()
        entries.filter { entry ->
            OfflineVisibilityLogic.shouldShowAgent(
                online = entry.online,
                pendingApprovalsCount = pendingCounts[entry.identity] ?: 0,
                showOfflineAgents = showOfflineAgents,
                hasSearchQuery = searching,
            ) && (
                !searching ||
                    entry.displayName.lowercase().contains(q) ||
                    entry.machineLabel.lowercase().contains(q) ||
                    entry.kind.lowercase().contains(q)
                )
        }
    }
    val emptyBecauseAllOffline = OfflineVisibilityLogic.isEmptyBecauseAllOffline(
        totalCount = entries.size,
        visibleCount = filteredEntries.size,
        showOfflineAgents = showOfflineAgents,
        hasSearchQuery = query.trim().isNotEmpty(),
    )

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .navigationBarsPadding(),
    ) {
        // Top bar
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card)
                .statusBarsPadding(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.quotas_back_cd),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.quotas_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = stringResource(R.string.quotas_sorted_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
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
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(colors.border),
            )
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item(key = "quotas_search") {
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

            if (filteredEntries.isEmpty()) {
                item(key = "quotas_empty") {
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
                                    imageVector = Icons.Outlined.DataUsage,
                                    contentDescription = null,
                                    tint = colors.brandInk,
                                    modifier = Modifier.size(26.dp),
                                )
                            }
                            Text(
                                text = stringResource(
                                    if (emptyBecauseAllOffline) R.string.offline_hidden_empty_title
                                    else R.string.quotas_empty_title,
                                ),
                                style = MaterialTheme.typography.titleLarge,
                                textAlign = TextAlign.Center,
                            )
                            Text(
                                text = stringResource(
                                    if (emptyBecauseAllOffline) R.string.offline_hidden_empty_quotas_body
                                    else R.string.quotas_empty_body,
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
                items(filteredEntries, key = { it.identity }) { entry ->
                    QuotaOverviewCard(
                        entry = entry,
                        nowMs = nowMs,
                        onClick = { selectedIdentity = entry.identity },
                    )
                }
            }

            item(key = "quotas_bottom_spacer") {
                Spacer(Modifier.height(12.dp))
            }
        }
    }

    val activeId = selectedIdentity
    if (activeId != null) {
        val entry = entries.find { it.identity == activeId }
        val card = cards[activeId]
        val admin = adminAgents.find { it.id == activeId }
        QuotaDetailSheet(
            displayName = entry?.displayName ?: card?.displayName ?: activeId.substringAfter(':', activeId),
            identity = activeId,
            machineLabel = entry?.machineLabel.orEmpty(),
            card = card,
            overrideUntil = QuotaLogic.activeQuotaOverrideUntil(admin, nowMs),
            onDismiss = { selectedIdentity = null },
            nowMs = nowMs,
        )
    }
}

@Composable
private fun QuotaOverviewCard(
    entry: QuotaOverviewEntry,
    nowMs: Long,
    onClick: () -> Unit,
) {
    val colors = KoineTheme.colors
    val cardCd = stringResource(R.string.quotas_card_hint_cd, entry.displayName)
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .semantics { contentDescription = cardCd }
            .testTag("quota_row_${entry.identity}"),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = if (entry.pause != null) colors.dangerBorder else colors.border,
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
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(
                                    if (entry.online) colors.online else colors.mutedForeground.copy(alpha = 0.5f),
                                ),
                        )
                        Text(
                            text = entry.displayName,
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (entry.kind.isNotBlank()) {
                            ClientIcon(kind = entry.kind)
                        }
                    }

                    val planPart = entry.state.quota.plan?.takeIf { it.isNotBlank() }
                    val metaText = listOfNotNull(
                        entry.machineLabel,
                        planPart,
                    ).joinToString(" · ")
                    Text(
                        text = metaText,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (entry.pause != null) {
                QuotaPauseBanner(pause = entry.pause, nowMs = nowMs, showDetails = false)
            }

            if (!entry.overrideUntil.isNullOrBlank()) {
                QuotaOverrideBanner(overrideUntil = entry.overrideUntil, nowMs = nowMs)
            }

            AgentQuotaCompactStrip(
                state = entry.state,
                tightest = entry.tightest,
                nowMs = nowMs,
            )
        }
    }
}
