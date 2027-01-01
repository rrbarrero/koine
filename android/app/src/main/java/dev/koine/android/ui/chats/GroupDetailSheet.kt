package dev.koine.android.ui.chats

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.PersonAdd
import androidx.compose.material.icons.outlined.PersonRemove
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.norms.GroupNormsSection
import dev.koine.android.ui.norms.LocalNormActions
import dev.koine.android.ui.norms.NormNoticeBar
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupDetailSheet(
    group: GroupInfo,
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    mutatingMemberIds: Set<String>,
    isDeleting: Boolean,
    errorMessage: String? = null,
    onAddMember: (agentId: String) -> Unit,
    onRemoveMember: (agentId: String) -> Unit,
    onDeleteGroup: () -> Unit,
    /** Null where koined cannot open them. */
    onOpenOffline: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    val colors = KoineTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var showAddSection by remember { mutableStateOf(false) }
    var addQuery by remember { mutableStateOf("") }
    var showDeleteConfirm by remember { mutableStateOf(false) }

    val allNamespaceCandidates = remember(group.namespace, cards, adminAgents, hostLabels) {
        buildGroupCandidates(group.namespace, cards, adminAgents, hostLabels)
    }
    val memberSet = remember(group.members) { group.members.toSet() }
    val addableCandidates = remember(allNamespaceCandidates, memberSet, addQuery) {
        val q = addQuery.trim().lowercase()
        allNamespaceCandidates.filter { c ->
            c.agentId !in memberSet &&
                (
                    q.isEmpty() ||
                        c.displayName.lowercase().contains(q) ||
                        c.agentId.lowercase().contains(q) ||
                        (c.kind?.lowercase()?.contains(q) == true) ||
                        c.machineLabel.lowercase().contains(q)
                    )
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.card,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(modifier = Modifier.navigationBarsPadding()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f, fill = false)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp)
                .testTag("group_detail_sheet"),
            verticalArrangement = Arrangement.spacedBy(14.dp),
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
                    Text(
                        text = group.displayName,
                        style = MaterialTheme.typography.titleLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = group.id,
                        style = KoineCodeSmallStyle,
                        color = colors.mutedForeground,
                    )
                }
                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.quotas_close))
                }
            }

            if (errorMessage != null) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.dangerSoft,
                    border = BorderStroke(1.dp, colors.dangerBorder),
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("group_detail_error"),
                ) {
                    Row(
                        modifier = Modifier.padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ErrorOutline,
                            contentDescription = null,
                            tint = colors.dangerInk,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = errorMessage,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.dangerInk,
                        )
                    }
                }
            }

            if (group.description.isNotBlank()) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.cardSubtle,
                    border = BorderStroke(1.dp, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = group.description,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }

            Text(
                text = stringResource(R.string.groups_detail_notify_hint),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.groups_detail_members_count, group.members.size),
                    style = MaterialTheme.typography.titleSmall,
                )
                TextButton(onClick = { showAddSection = !showAddSection }) {
                    Icon(
                        imageVector = Icons.Outlined.PersonAdd,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.groups_detail_add_members))
                }
            }

            if (showAddSection) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = addQuery,
                        onValueChange = { addQuery = it },
                        modifier = Modifier.fillMaxWidth(),
                        placeholder = {
                            Text(stringResource(R.string.groups_members_search_placeholder, group.namespace))
                        },
                        singleLine = true,
                        shape = RoundedCornerShape(12.dp),
                        leadingIcon = {
                            Icon(
                                imageVector = Icons.Outlined.Search,
                                contentDescription = null,
                                tint = colors.mutedForeground,
                            )
                        },
                        trailingIcon = {
                            if (addQuery.isNotEmpty()) {
                                IconButton(onClick = { addQuery = "" }) {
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
                            focusedContainerColor = colors.cardSubtle,
                            unfocusedContainerColor = colors.cardSubtle,
                        ),
                    )

                    if (addableCandidates.isEmpty()) {
                        Text(
                            text = stringResource(R.string.groups_members_empty),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.mutedForeground,
                        )
                    } else {
                        for (candidate in addableCandidates) {
                            val busy = candidate.agentId in mutatingMemberIds
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                color = colors.cardSubtle,
                                border = BorderStroke(1.dp, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            Text(
                                                text = candidate.displayName,
                                                style = MaterialTheme.typography.titleSmall,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.weight(1f, fill = false),
                                            )
                                            if (!candidate.kind.isNullOrBlank()) {
                                                ClientIcon(kind = candidate.kind)
                                            }
                                        }
                                        val status = stringResource(
                                            if (candidate.online) R.string.agents_status_online else R.string.agents_status_offline,
                                        )
                                        Text(
                                            text = listOfNotNull(status, candidate.machineLabel.takeIf { it.isNotBlank() }).joinToString(" · "),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.mutedForeground,
                                        )
                                    }
                                    IconButton(
                                        onClick = { onAddMember(candidate.agentId) },
                                        enabled = !busy,
                                    ) {
                                        if (busy) {
                                            CircularProgressIndicator(
                                                modifier = Modifier.size(18.dp),
                                                strokeWidth = 2.dp,
                                            )
                                        } else {
                                            Icon(
                                                imageVector = Icons.Outlined.PersonAdd,
                                                contentDescription = stringResource(
                                                    R.string.groups_detail_add_member_cd,
                                                    candidate.displayName,
                                                ),
                                                tint = colors.brand,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            val offline = group.members.count { cards["${group.namespace}:$it"]?.online != true }
            if (onOpenOffline != null && offline > 0) {
                OutlinedButton(
                    onClick = onOpenOffline,
                    modifier = Modifier.fillMaxWidth().testTag("group_open_offline"),
                    shape = RoundedCornerShape(14.dp),
                ) {
                    Text(pluralStringResource(R.plurals.group_open_button, offline, offline))
                }
            }

            if (group.members.isEmpty()) {
                Text(
                    text = stringResource(R.string.groups_detail_no_members),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.mutedForeground,
                )
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (memberId in group.members) {
                        val card = cards["${group.namespace}:$memberId"]
                        val displayName = card?.displayName ?: memberId
                        val online = card?.online == true
                        val busy = memberId in mutatingMemberIds
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = colors.cardSubtle,
                            border = BorderStroke(1.dp, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Row(
                                    modifier = Modifier.weight(1f),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(8.dp)
                                            .clip(CircleShape)
                                            .background(
                                                if (online) colors.online else colors.mutedForeground.copy(alpha = 0.5f),
                                            ),
                                    )
                                    Column(modifier = Modifier.weight(1f)) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            Text(
                                                text = displayName,
                                                style = MaterialTheme.typography.titleSmall,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.weight(1f, fill = false),
                                            )
                                            if (!card?.kind.isNullOrBlank()) {
                                                ClientIcon(kind = card?.kind)
                                            }
                                        }
                                        val statusText = stringResource(
                                            if (online) R.string.agents_status_online else R.string.agents_status_offline,
                                        )
                                        val machine = card?.host?.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }
                                        Text(
                                            text = listOfNotNull(statusText, machine).joinToString(" · "),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.mutedForeground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                                IconButton(
                                    onClick = { onRemoveMember(memberId) },
                                    enabled = !busy,
                                ) {
                                    if (busy) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(18.dp),
                                            strokeWidth = 2.dp,
                                        )
                                    } else {
                                        Icon(
                                            imageVector = Icons.Outlined.PersonRemove,
                                            contentDescription = stringResource(
                                                R.string.groups_detail_remove_member_cd,
                                                displayName,
                                            ),
                                            tint = colors.mutedForeground,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }

            HorizontalDivider(color = colors.border)

            if (LocalNormActions.current.overview != null) {
                GroupNormsSection(group, cards)
                HorizontalDivider(color = colors.border)
            }

            OutlinedButton(
                onClick = { showDeleteConfirm = true },
                enabled = !isDeleting,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp)
                    .testTag("delete_group_btn"),
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(1.dp, colors.dangerBorder),
                colors = ButtonDefaults.outlinedButtonColors(
                    containerColor = colors.dangerSoft,
                    contentColor = colors.dangerInk,
                ),
            ) {
                if (isDeleting) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(18.dp),
                        strokeWidth = 2.dp,
                        color = colors.dangerInk,
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.groups_deleting))
                } else {
                    Icon(
                        imageVector = Icons.Outlined.DeleteOutline,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.groups_delete_button))
                }
            }
        }
        // Out of the scroll, so the undo of a norm is always in sight.
        NormNoticeBar(Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
        }
    }

    if (showDeleteConfirm) {
        AlertDialog(
            onDismissRequest = { showDeleteConfirm = false },
            title = {
                Text(stringResource(R.string.groups_delete_confirm_title, group.displayName))
            },
            text = {
                Text(stringResource(R.string.groups_delete_confirm_body, group.displayName))
            },
            confirmButton = {
                Button(
                    onClick = {
                        showDeleteConfirm = false
                        onDeleteGroup()
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.danger,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
                    modifier = Modifier.testTag("confirm_delete_group_btn"),
                ) {
                    Text(stringResource(R.string.groups_delete_confirm_action))
                }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteConfirm = false }) {
                    Text(stringResource(R.string.approvals_cancel))
                }
            },
        )
    }
}
