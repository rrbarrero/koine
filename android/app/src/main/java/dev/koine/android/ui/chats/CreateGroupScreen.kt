package dev.koine.android.ui.chats

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.AutoFixHigh
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.groups.GroupLogic
import dev.koine.android.data.groups.GroupNameValidationError
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.NamespaceRecord
import dev.koine.android.ui.theme.KoineTheme

data class GroupMemberCandidate(
    val agentId: String,
    val identity: String,
    val displayName: String,
    val kind: String?,
    val machineLabel: String,
    val online: Boolean,
)

data class CreateGroupDraft(
    val namespace: String = "",
    val name: String = "",
    val description: String = "",
    val selectedMemberIds: Set<String> = emptySet(),
)

data class CreateGroupUiState(
    val isSubmitting: Boolean = false,
    val errorMessage: String? = null,
    val createdGroupId: String? = null,
    val createdNamespace: String = "default",
    val createdGroupName: String = "",
    val failedMembers: Map<String, String> = emptyMap(),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CreateGroupScreen(
    namespaces: List<NamespaceRecord>,
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
    createState: CreateGroupUiState,
    draft: CreateGroupDraft = CreateGroupDraft(),
    onDraftChange: (CreateGroupDraft) -> Unit = {},
    onBack: () -> Unit,
    onCreate: (namespace: String, name: String, description: String, memberIds: List<String>) -> Unit,
    onRetryFailedMembers: () -> Unit,
    onOpenCreatedGroup: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val availableNamespaces = remember(namespaces, cards, adminAgents) {
        val fromApi = namespaces.map { it.name }.filter { it.isNotBlank() }
        if (fromApi.isNotEmpty()) {
            fromApi.distinct()
        } else {
            (cards.values.map { it.namespace } + adminAgents.map { it.namespace })
                .filter { it.isNotBlank() }
                .distinct()
                .ifEmpty { listOf("default") }
        }
    }

    val selectedNamespace = remember(draft.namespace, availableNamespaces) {
        draft.namespace.takeIf { it in availableNamespaces } ?: availableNamespaces.first()
    }
    LaunchedEffect(availableNamespaces, draft.namespace) {
        if (draft.namespace.isBlank() || draft.namespace !in availableNamespaces) {
            onDraftChange(draft.copy(namespace = availableNamespaces.first()))
        }
    }

    val name = draft.name
    var nameTouched by rememberSaveable { mutableStateOf(draft.name.isNotEmpty()) }
    val description = draft.description
    var memberSearch by rememberSaveable { mutableStateOf("") }
    val selectedMemberIds = draft.selectedMemberIds

    // Clear selected members that don't belong to the newly chosen namespace.
    val candidates = remember(selectedNamespace, cards, adminAgents, hostLabels) {
        buildGroupCandidates(selectedNamespace, cards, adminAgents, hostLabels)
    }
    LaunchedEffect(selectedNamespace, candidates) {
        val validIds = candidates.map { it.agentId }.toSet()
        val pruned = draft.selectedMemberIds.intersect(validIds)
        if (pruned != draft.selectedMemberIds) {
            onDraftChange(draft.copy(selectedMemberIds = pruned))
        }
    }

    val filteredCandidates = remember(candidates, memberSearch) {
        val q = memberSearch.trim().lowercase()
        if (q.isEmpty()) {
            candidates
        } else {
            candidates.filter {
                it.displayName.lowercase().contains(q) ||
                    it.agentId.lowercase().contains(q) ||
                    (it.kind?.lowercase()?.contains(q) == true) ||
                    it.machineLabel.lowercase().contains(q)
            }
        }
    }

    val nameValidation = remember(name) { GroupLogic.validateGroupName(name) }
    val descValid = remember(description) { GroupLogic.isValidDescription(description) }
    val hasPartialFailure = createState.createdGroupId != null && createState.failedMembers.isNotEmpty()

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .imePadding()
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
                        contentDescription = stringResource(R.string.chats_back_cd),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Text(
                    text = stringResource(R.string.groups_create_title),
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(colors.border),
            )
        }

        if (hasPartialFailure) {
            // Partial failure state: group already exists, only retry failed members!
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item(key = "partial_banner") {
                    Surface(
                        shape = RoundedCornerShape(16.dp),
                        color = colors.amberSoft,
                        border = BorderStroke(1.dp, colors.amberBorder),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.WarningAmber,
                                    contentDescription = null,
                                    tint = colors.amberInk,
                                )
                                Text(
                                    text = stringResource(R.string.groups_partial_title),
                                    style = MaterialTheme.typography.titleMedium,
                                    color = colors.amberInk,
                                )
                            }
                            Text(
                                text = stringResource(
                                    R.string.groups_partial_body,
                                    createState.createdGroupName,
                                ),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.amberInk,
                            )
                        }
                    }
                }

                items(createState.failedMembers.entries.toList(), key = { it.key }) { (agentId, reason) ->
                    val displayName = cards["${createState.createdNamespace}:$agentId"]?.displayName ?: agentId
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.dangerBorder),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = displayName,
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            Text(
                                text = reason,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.dangerInk,
                            )
                        }
                    }
                }

                item(key = "partial_actions") {
                    Column(
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Button(
                            onClick = onRetryFailedMembers,
                            enabled = !createState.isSubmitting,
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(48.dp)
                                .testTag("retry_failed_members_btn"),
                            shape = RoundedCornerShape(14.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                        ) {
                            if (createState.isSubmitting) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onPrimary,
                                )
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.groups_retrying_members))
                            } else {
                                Text(stringResource(R.string.groups_retry_failed_members))
                            }
                        }

                        OutlinedButton(
                            onClick = onOpenCreatedGroup,
                            enabled = !createState.isSubmitting,
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(48.dp),
                            shape = RoundedCornerShape(14.dp),
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(stringResource(R.string.groups_open_created_group))
                        }
                    }
                }
            }
            return
        }

        // Standard creation form
        LazyColumn(
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            if (createState.errorMessage != null) {
                item(key = "create_error") {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = colors.dangerSoft,
                        border = BorderStroke(1.dp, colors.dangerBorder),
                        modifier = Modifier.fillMaxWidth(),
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
                                text = createState.errorMessage,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.dangerInk,
                            )
                        }
                    }
                }
            }

            if (availableNamespaces.size > 1) {
                item(key = "namespace_picker") {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = stringResource(R.string.groups_namespace_label),
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            for (ns in availableNamespaces) {
                                FilterChip(
                                    selected = selectedNamespace == ns,
                                    onClick = { onDraftChange(draft.copy(namespace = ns)) },
                                    label = { Text(ns) },
                                    colors = FilterChipDefaults.filterChipColors(
                                        selectedContainerColor = colors.brandSoft,
                                        selectedLabelColor = colors.brandInk,
                                    ),
                                )
                            }
                        }
                    }
                }
            }

            item(key = "name_field") {
                val showError = nameTouched && !nameValidation.isValid
                val errorText = when (nameValidation.error) {
                    GroupNameValidationError.Empty -> stringResource(R.string.groups_name_error_empty)
                    GroupNameValidationError.TooLong -> stringResource(R.string.groups_name_error_too_long)
                    GroupNameValidationError.InvalidCharacters -> stringResource(R.string.groups_name_error_invalid)
                    null -> null
                }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    OutlinedTextField(
                        value = name,
                        onValueChange = {
                            onDraftChange(draft.copy(name = it))
                            nameTouched = true
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("create_group_name_input"),
                        label = { Text(stringResource(R.string.groups_name_label)) },
                        placeholder = { Text(stringResource(R.string.groups_name_placeholder)) },
                        singleLine = true,
                        isError = showError,
                        supportingText = {
                            Text(
                                text = if (showError && errorText != null) {
                                    errorText
                                } else {
                                    stringResource(R.string.groups_name_immutable_hint)
                                },
                            )
                        },
                        shape = RoundedCornerShape(14.dp),
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.brand,
                            unfocusedBorderColor = colors.border,
                            focusedContainerColor = colors.card,
                            unfocusedContainerColor = colors.card,
                        ),
                    )

                    val suggestion = nameValidation.suggestion
                    if (!nameValidation.isValid && suggestion != null) {
                        AssistChip(
                            onClick = {
                                onDraftChange(draft.copy(name = suggestion))
                                nameTouched = true
                            },
                            modifier = Modifier.testTag("create_group_name_suggestion"),
                            label = {
                                Text(stringResource(R.string.groups_name_suggestion, suggestion))
                            },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.AutoFixHigh,
                                    contentDescription = null,
                                    modifier = Modifier.size(16.dp),
                                )
                            },
                            colors = AssistChipDefaults.assistChipColors(
                                containerColor = colors.brandSoft,
                                labelColor = colors.brandInk,
                                leadingIconContentColor = colors.brandInk,
                            ),
                        )
                    }
                }
            }

            item(key = "description_field") {
                OutlinedTextField(
                    value = description,
                    onValueChange = { onDraftChange(draft.copy(description = it)) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("create_group_desc_input"),
                    label = { Text(stringResource(R.string.groups_description_label)) },
                    placeholder = { Text(stringResource(R.string.groups_description_placeholder)) },
                    minLines = 2,
                    maxLines = 4,
                    isError = !descValid,
                    supportingText = if (!descValid) {
                        { Text(stringResource(R.string.groups_description_too_long)) }
                    } else {
                        null
                    },
                    shape = RoundedCornerShape(14.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                    ),
                )
            }

            item(key = "members_header") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.groups_members_section, selectedMemberIds.size),
                        style = MaterialTheme.typography.titleSmall,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    OutlinedTextField(
                        value = memberSearch,
                        onValueChange = { memberSearch = it },
                        modifier = Modifier.fillMaxWidth(),
                        placeholder = {
                            Text(stringResource(R.string.groups_members_search_placeholder, selectedNamespace))
                        },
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
                            if (memberSearch.isNotEmpty()) {
                                IconButton(onClick = { memberSearch = "" }) {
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

            if (filteredCandidates.isEmpty()) {
                item(key = "members_empty") {
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = stringResource(R.string.groups_members_empty),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.mutedForeground,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                }
            } else {
                items(filteredCandidates, key = { it.identity }) { candidate ->
                    val checked = candidate.agentId in selectedMemberIds
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, if (checked) colors.brand else colors.border),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(14.dp))
                            .clickable {
                                val next = if (checked) {
                                    selectedMemberIds - candidate.agentId
                                } else {
                                    selectedMemberIds + candidate.agentId
                                }
                                onDraftChange(draft.copy(selectedMemberIds = next))
                            },
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Checkbox(
                                checked = checked,
                                onCheckedChange = { isChecked ->
                                    val next = if (isChecked) {
                                        selectedMemberIds + candidate.agentId
                                    } else {
                                        selectedMemberIds - candidate.agentId
                                    }
                                    onDraftChange(draft.copy(selectedMemberIds = next))
                                },
                            )
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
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
                                                if (candidate.online) colors.online else colors.mutedForeground.copy(alpha = 0.5f),
                                            ),
                                    )
                                    Text(
                                        text = candidate.displayName,
                                        style = MaterialTheme.typography.titleSmall,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false),
                                    )
                                    if (!candidate.kind.isNullOrBlank()) {
                                        Surface(
                                            shape = RoundedCornerShape(6.dp),
                                            color = colors.brandSoft,
                                        ) {
                                            Text(
                                                text = candidate.kind,
                                                style = MaterialTheme.typography.labelSmall,
                                                color = colors.brandInk,
                                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                            )
                                        }
                                    }
                                }
                                val statusStr = stringResource(
                                    if (candidate.online) R.string.agents_status_online else R.string.agents_status_offline,
                                )
                                val sub = listOfNotNull(
                                    statusStr,
                                    candidate.machineLabel.takeIf { it.isNotBlank() },
                                ).joinToString(" · ")
                                Text(
                                    text = sub,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.mutedForeground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }

            item(key = "notify_hint") {
                Text(
                    text = stringResource(R.string.groups_detail_notify_hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
        }

        // Sticky bottom action bar
        Surface(
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                Button(
                    onClick = {
                        nameTouched = true
                        if (nameValidation.isValid && descValid) {
                            onCreate(
                                selectedNamespace,
                                name,
                                description.trim(),
                                selectedMemberIds.toList(),
                            )
                        }
                    },
                    enabled = !createState.isSubmitting && nameValidation.isValid && descValid,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp)
                        .testTag("create_group_submit_btn"),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                ) {
                    if (createState.isSubmitting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.groups_creating))
                    } else {
                        Text(stringResource(R.string.groups_create_submit))
                    }
                }
            }
        }
    }
}

internal fun buildGroupCandidates(
    namespace: String,
    cards: Map<String, AgentCard>,
    adminAgents: List<AdminAgentRecord>,
    hostLabels: Map<String, String>,
): List<GroupMemberCandidate> {
    val byAgentId = LinkedHashMap<String, GroupMemberCandidate>()

    for (card in cards.values) {
        if (card.namespace != namespace) continue
        if (!ChatLogic.isChatCapableAgent(card.kind)) continue
        val machine = card.host.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }.orEmpty()
        byAgentId[card.id] = GroupMemberCandidate(
            agentId = card.id,
            identity = card.identity,
            displayName = card.displayName,
            kind = card.kind,
            machineLabel = machine,
            online = card.online,
        )
    }

    for (admin in adminAgents) {
        if (admin.namespace != namespace || !admin.enabled) continue
        val agentId = admin.agentId.takeIf { it.isNotBlank() }
            ?: admin.id.substringAfter(':', admin.id)
        if (agentId == "operator") continue
        if (agentId !in byAgentId) {
            val machine = admin.machine?.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }.orEmpty()
            byAgentId[agentId] = GroupMemberCandidate(
                agentId = agentId,
                identity = admin.id,
                displayName = agentId,
                kind = null,
                machineLabel = machine,
                online = false,
            )
        }
    }

    return byAgentId.values.sortedWith(
        compareByDescending<GroupMemberCandidate> { it.online }
            .thenBy { it.displayName.lowercase() },
    )
}
