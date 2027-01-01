package dev.koine.android.ui.proposals

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.proposals.EditableProposalItem
import dev.koine.android.data.proposals.ProposalEditDraft
import dev.koine.android.data.proposals.ProposalEditLogic
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun ProposalEditScreen(
    proposal: Proposal,
    latestServerProposal: Proposal?,
    draft: ProposalEditDraft,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    isSubmitting: Boolean,
    errorMessage: String?,
    onDraftChange: (ProposalEditDraft) -> Unit,
    onRebaseToLatest: (Proposal) -> Unit = {},
    onCancel: () -> Unit,
    onApproveEdited: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val namespace = proposalNamespace(proposal)
    val proposer = displayAgentName(namespace, proposal.agent, cards)
    val serverGone = latestServerProposal == null
    val serverVersionChanged = latestServerProposal != null && latestServerProposal.version != draft.baseVersion
    val canSubmit = !isSubmitting && draft.canApprove && !serverGone && !serverVersionChanged
    var showDiscardConfirm by rememberSaveable(proposal.id) { mutableStateOf(false) }

    val requestExit: () -> Unit = {
        if (!isSubmitting) {
            if (ProposalEditLogic.hasUnsavedChanges(proposal, draft)) {
                showDiscardConfirm = true
            } else {
                onCancel()
            }
        }
    }

    BackHandler(enabled = !isSubmitting) {
        requestExit()
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .imePadding(),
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
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(
                    onClick = requestExit,
                    enabled = !isSubmitting,
                    modifier = Modifier.testTag("proposal_edit_back_btn"),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.action_back),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.proposals_edit_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = stringResource(R.string.proposals_proposed_by, proposer),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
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

        // Above the list and not in it: a list keeps its place when something is put before
        // what it shows, so the reason why Approve is off would be out of sight. Only the one
        // that matters now, and short: with the keyboard open there is little room left.
        val noticeModifier = Modifier.padding(start = 16.dp, top = 8.dp, end = 16.dp)
        if (serverGone) {
            ProposalWarningBanner(
                text = stringResource(R.string.proposals_edit_gone),
                modifier = noticeModifier,
                isDanger = true,
            )
        } else if (serverVersionChanged) {
            ProposalWarningBanner(
                text = stringResource(R.string.proposals_edit_version_changed),
                modifier = noticeModifier.testTag("proposal_edit_version_banner"),
                actionLabel = stringResource(R.string.proposals_edit_review_current),
                onAction = { onRebaseToLatest(latestServerProposal) },
            )
        } else if (!errorMessage.isNullOrBlank()) {
            ProposalWarningBanner(
                text = errorMessage,
                modifier = noticeModifier,
                isDanger = true,
            )
        }

        LazyColumn(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            items(draft.items, key = { it.index }) { item ->
                EditableProposalItemCard(
                    namespace = namespace,
                    maxNormLength = draft.maxNormLength,
                    editable = item,
                    showIncludeToggle = draft.items.size > 1 || !item.isKnownKind,
                    cards = cards,
                    groups = groups,
                    enabled = !isSubmitting,
                    onToggleKeep = { keep ->
                        onDraftChange(ProposalEditLogic.toggleKeep(draft, item.index, keep))
                    },
                    onUpdateText = { value ->
                        onDraftChange(ProposalEditLogic.updateText(draft, item.index, value))
                    },
                    onToggleMember = { member, included ->
                        onDraftChange(ProposalEditLogic.toggleMember(draft, item.index, member, included))
                    },
                )
            }

            if (draft.keptItems.isEmpty()) {
                item(key = "edit_none_kept") {
                    ProposalWarningBanner(
                        text = stringResource(R.string.proposals_edit_nothing_kept),
                    )
                }
            } else if (draft.hasKeptUnknownKind) {
                item(key = "edit_unknown_kept") {
                    ProposalWarningBanner(
                        text = stringResource(R.string.proposals_edit_unknown_kept),
                        isDanger = true,
                    )
                }
            }
        }

        // Bottom action bar
        Surface(
            modifier = Modifier.fillMaxWidth(),
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = requestExit,
                    enabled = !isSubmitting,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("proposal_edit_cancel_btn"),
                    shape = RoundedCornerShape(12.dp),
                ) {
                    Text(stringResource(R.string.action_cancel))
                }
                Button(
                    onClick = onApproveEdited,
                    enabled = canSubmit,
                    modifier = Modifier
                        .weight(1.4f)
                        .testTag("proposal_edit_approve_btn"),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                ) {
                    if (isSubmitting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                    } else {
                        Text(stringResource(R.string.proposals_action_approve_edited))
                    }
                }
            }
        }
    }

    if (showDiscardConfirm) {
        AlertDialog(
            onDismissRequest = { showDiscardConfirm = false },
            title = {
                Text(
                    text = stringResource(R.string.proposals_edit_discard_title),
                    style = MaterialTheme.typography.titleLarge,
                )
            },
            text = {
                Text(
                    text = stringResource(R.string.proposals_edit_discard_body),
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        showDiscardConfirm = false
                        onCancel()
                    },
                    modifier = Modifier.testTag("proposal_edit_discard_confirm"),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.danger),
                ) {
                    Text(stringResource(R.string.proposals_edit_discard_confirm))
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { showDiscardConfirm = false },
                    modifier = Modifier.testTag("proposal_edit_keep_editing"),
                ) {
                    Text(stringResource(R.string.proposals_edit_keep_editing))
                }
            },
        )
    }
}

@Composable
private fun EditableProposalItemCard(
    namespace: String,
    maxNormLength: Int?,
    editable: EditableProposalItem,
    showIncludeToggle: Boolean,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    enabled: Boolean,
    onToggleKeep: (Boolean) -> Unit,
    onUpdateText: (String) -> Unit,
    onToggleMember: (String, Boolean) -> Unit,
) {
    val colors = KoineTheme.colors
    val orig = editable.original
    val title = changeTitle(
        namespace = namespace,
        kind = orig.kind,
        agent = orig.agent,
        role = editable.role,
        group = orig.group,
        cards = cards,
        groups = groups,
    )

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, if (!editable.isKnownKind && editable.keep) colors.dangerBorder else colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.onSurface,
            )

            if (showIncludeToggle) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Checkbox(
                        checked = editable.keep,
                        onCheckedChange = onToggleKeep,
                        enabled = enabled,
                        modifier = Modifier.testTag("proposal_edit_keep_${editable.index}"),
                    )
                    Text(
                        text = stringResource(R.string.proposals_edit_include),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }

            if (!editable.isKnownKind) {
                ProposalWarningBanner(
                    text = stringResource(R.string.proposals_warn_unknown_kind, orig.kind),
                    isDanger = editable.keep,
                )
            }

            val problem = ProposalLogic.itemProblem(orig)
            if (problem != null) {
                ProposalWarningBanner(
                    text = stringResource(R.string.proposals_warn_problem, problem),
                    isDanger = editable.keep,
                )
            }

            if (editable.keep && orig.kind == "remove_norm") {
                Text(
                    text = stringResource(R.string.proposals_norm_deleted),
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.mutedForeground,
                )
                ProposalPlainText(text = orig.now.norm.orEmpty())
            }

            if (editable.keep && editable.isKnownKind) {
                EditableTextFieldSection(
                    maxNormLength = maxNormLength,
                    editable = editable,
                    enabled = enabled,
                    onUpdateText = onUpdateText,
                )

                OtherNorms(orig)

                if (orig.kind in setOf("create_group", "add_members", "remove_members") &&
                    orig.members.isNotEmpty()
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        val label = when (orig.kind) {
                            "add_members" -> stringResource(R.string.proposals_label_new_members)
                            "remove_members" -> stringResource(R.string.proposals_label_leaving_members)
                            else -> stringResource(R.string.proposals_label_members)
                        }
                        Text(
                            text = label,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.mutedForeground,
                        )
                        orig.members.forEach { member ->
                            val checked = member in editable.members
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Checkbox(
                                    checked = checked,
                                    onCheckedChange = { onToggleMember(member, it) },
                                    enabled = enabled,
                                    modifier = Modifier.testTag("proposal_edit_member_${editable.index}_$member"),
                                )
                                Text(
                                    text = displayAgentName(namespace, member, cards),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun EditableTextFieldSection(
    maxNormLength: Int?,
    editable: EditableProposalItem,
    enabled: Boolean,
    onUpdateText: (String) -> Unit,
) {
    val value = editable.textFieldValue() ?: return
    val colors = KoineTheme.colors
    val kind = editable.original.kind
    val maxUtf16 = if (editable.isNormText) maxNormLength else ProposalLogic.maxTextLength(kind) ?: return
    val maxUtf8 = ProposalLogic.maxTextUtf8Bytes(kind)
    val utf16Count = ProposalLogic.trimmedUtf16Length(value)
    val utf8Count = ProposalLogic.trimmedUtf8ByteLength(value)
    val overLimit = !editable.textFitsLimit(maxNormLength)

    val currentText = when (kind) {
        "set_role" -> editable.original.now.role.orEmpty()
        "describe_group", "create_group" -> editable.original.now.description.orEmpty()
        "rename_group" -> editable.original.now.shownName.orEmpty()
        "reword_norm" -> editable.original.now.norm.orEmpty()
        else -> ""
    }

    if (currentText.isNotEmpty()) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                text = stringResource(R.string.proposals_state_now),
                style = MaterialTheme.typography.labelSmall,
                color = colors.mutedForeground,
            )
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = colors.cardSubtle,
                border = BorderStroke(1.dp, colors.border),
            ) {
                ProposalPlainText(
                    text = currentText,
                    modifier = Modifier.padding(10.dp),
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }

    OutlinedTextField(
        value = value,
        onValueChange = onUpdateText,
        enabled = enabled,
        modifier = Modifier
            .fillMaxWidth()
            .testTag("proposal_edit_text_${editable.index}"),
        label = { Text(stringResource(R.string.proposals_edit_what_will_be)) },
        singleLine = kind == "rename_group",
        minLines = if (kind == "rename_group") 1 else 3,
        isError = overLimit,
        shape = RoundedCornerShape(12.dp),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.brand,
            unfocusedBorderColor = colors.border,
            focusedContainerColor = colors.card,
            unfocusedContainerColor = colors.card,
        ),
    )

    val counterText = if (maxUtf16 == null) {
        stringResource(R.string.proposals_length_chars_only, utf16Count)
    } else if (maxUtf8 != null) {
        stringResource(R.string.proposals_length_chars_bytes, utf16Count, maxUtf16, utf8Count, maxUtf8)
    } else {
        stringResource(R.string.proposals_length_chars, utf16Count, maxUtf16)
    }
    Text(
        text = counterText,
        style = MaterialTheme.typography.labelSmall,
        color = if (overLimit) colors.dangerInk else colors.mutedForeground,
    )

    InvisibleCharactersBanner(
        text = value,
        onRemoveInvisible = if (enabled) {
            { onUpdateText(ProposalLogic.withoutInvisible(value)) }
        } else {
            null
        },
    )
}
