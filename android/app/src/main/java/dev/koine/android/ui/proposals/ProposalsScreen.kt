package dev.koine.android.ui.proposals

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
import androidx.compose.material.icons.outlined.HowToVote
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.data.proposals.ProposalEditDraft
import dev.koine.android.data.proposals.ProposalEditLogic
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.ProposalActionOutcome
import dev.koine.android.ui.norms.LocalNormActions
import dev.koine.android.ui.norms.NormNoticeBar
import dev.koine.android.ui.norms.NormsReviewCard
import dev.koine.android.ui.theme.KoineTheme

private val NullableProposalSaver: Saver<Proposal?, String> = Saver(
    save = { value ->
        if (value == null) "" else KoineJson.encodeToString(Proposal.serializer(), value)
    },
    restore = { raw ->
        if (raw.isEmpty()) null else runCatching { KoineJson.decodeFromString(Proposal.serializer(), raw) }.getOrNull()
    },
)

private val NullableDraftSaver: Saver<ProposalEditDraft?, String> = Saver(
    save = { value ->
        if (value == null) "" else KoineJson.encodeToString(ProposalEditDraft.serializer(), value)
    },
    restore = { raw ->
        if (raw.isEmpty()) null else runCatching {
            KoineJson.decodeFromString(ProposalEditDraft.serializer(), raw)
        }.getOrNull()
    },
)

@Composable
fun ProposalsScreen(
    overview: ProposalsOverview?,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    isLoading: Boolean,
    loadErrorMessage: String?,
    actionErrorMessage: String?,
    decidingIds: Set<String>,
    onRefresh: () -> Unit,
    onDismissActionError: () -> Unit,
    onApprove: (proposal: Proposal, changes: List<ProposalChange>?, onDone: (ProposalActionOutcome) -> Unit) -> Unit,
    onReject: (proposal: Proposal, reason: String, onDone: (ProposalActionOutcome) -> Unit) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val norms = LocalNormActions.current.overview
    val openProposals = overview?.open.orEmpty()
    val decidedProposals = overview?.decided.orEmpty()

    var editingProposal by rememberSaveable(stateSaver = NullableProposalSaver) { mutableStateOf<Proposal?>(null) }
    var editingDraft by rememberSaveable(stateSaver = NullableDraftSaver) { mutableStateOf<ProposalEditDraft?>(null) }
    var rejectingProposal by rememberSaveable(stateSaver = NullableProposalSaver) { mutableStateOf<Proposal?>(null) }
    var deletingProposal by rememberSaveable(stateSaver = NullableProposalSaver) { mutableStateOf<Proposal?>(null) }

    val activeEditProposal = editingProposal
    val activeDraft = editingDraft
    if (activeEditProposal != null && activeDraft != null) {
        val latestServerProposal = openProposals.find { it.id == activeEditProposal.id }
        ProposalEditScreen(
            proposal = activeEditProposal,
            latestServerProposal = latestServerProposal,
            draft = activeDraft,
            cards = cards,
            groups = groups,
            isSubmitting = activeEditProposal.id in decidingIds,
            errorMessage = actionErrorMessage,
            onDraftChange = { editingDraft = it },
            onRebaseToLatest = { latest ->
                editingProposal = latest
                editingDraft = ProposalEditLogic.rebaseDraft(activeDraft, latest)
            },
            onCancel = {
                editingProposal = null
                editingDraft = null
                onDismissActionError()
            },
            onApproveEdited = {
                val changes = activeDraft.toApprovedChanges() ?: return@ProposalEditScreen
                val baseProposal = activeEditProposal.copy(version = activeDraft.baseVersion)
                onApprove(baseProposal, changes) { outcome ->
                    // Keep ProposalEditScreen open on 409/404/network/400 so typed edits
                    // are never lost; the reload surfaces Review-against-current or gone.
                    if (outcome == ProposalActionOutcome.Success) {
                        editingProposal = null
                        editingDraft = null
                    }
                }
            },
            modifier = modifier,
        )
        return
    }

    val colors = KoineTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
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
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.action_back),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.proposals_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    val subtitle = when (openProposals.size) {
                        0 -> stringResource(R.string.proposals_entry_none)
                        1 -> stringResource(R.string.proposals_entry_open_one)
                        else -> stringResource(R.string.proposals_entry_open_many, openProposals.size)
                    }
                    Text(
                        text = subtitle,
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
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .navigationBarsPadding(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!actionErrorMessage.isNullOrBlank()) {
                item(key = "action_error") {
                    ActionErrorCard(
                        message = actionErrorMessage,
                        onDismiss = onDismissActionError,
                    )
                }
            }

            if (!loadErrorMessage.isNullOrBlank()) {
                item(key = "load_error") {
                    ProposalWarningBanner(
                        text = loadErrorMessage,
                        isDanger = true,
                    )
                }
            }

            val reviewing = NormLogic.toReview(norms).isNotEmpty()
            if (reviewing) {
                item(key = "norms_review") { NormsReviewCard(groups) }
            }

            if (isLoading && overview == null) {
                item(key = "loading") {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 48.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(color = colors.brand)
                    }
                }
            } else if (openProposals.isEmpty() && decidedProposals.isEmpty()) {
                if (!reviewing) item(key = "empty") {
                    ProposalsEmptyCard()
                }
            } else {
                if (openProposals.isNotEmpty()) {
                    item(key = "open_header") {
                        Text(
                            text = stringResource(R.string.proposals_open_section, openProposals.size),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.mutedForeground,
                            modifier = Modifier.padding(start = 4.dp),
                        )
                    }
                    items(openProposals, key = { "open_${it.id}" }) { proposal ->
                        OpenProposalCard(
                            proposal = proposal,
                            cards = cards,
                            groups = groups,
                            isSubmitting = proposal.id in decidingIds,
                            onApprove = {
                                if (proposal.items.any { it.kind == "delete_group" }) {
                                    onDismissActionError()
                                    deletingProposal = proposal
                                } else {
                                    onApprove(proposal, null) {}
                                }
                            },
                            onEdit = {
                                onDismissActionError()
                                editingProposal = proposal
                                editingDraft = ProposalEditLogic.startDraft(proposal, norms?.maxLength)
                            },
                            onReject = {
                                onDismissActionError()
                                rejectingProposal = proposal
                            },
                        )
                    }
                }

                if (decidedProposals.isNotEmpty()) {
                    item(key = "decided_header") {
                        Text(
                            text = stringResource(R.string.proposals_decided_section),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.mutedForeground,
                            modifier = Modifier.padding(start = 4.dp, top = 6.dp),
                        )
                    }
                    items(decidedProposals, key = { "decided_${it.id}" }) { proposal ->
                        DecidedProposalCard(
                            proposal = proposal,
                            cards = cards,
                            groups = groups,
                        )
                    }
                }
            }

            item(key = "bottom_spacer") {
                Spacer(Modifier.height(12.dp))
            }
        }
        NormNoticeBar(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp))
    }

    val toDelete = deletingProposal
    if (toDelete != null) {
        DeleteGroupConfirmDialog(
            proposal = toDelete,
            cards = cards,
            groups = groups,
            isSubmitting = toDelete.id in decidingIds,
            errorMessage = actionErrorMessage,
            onDismiss = {
                deletingProposal = null
                onDismissActionError()
            },
            onConfirm = {
                onApprove(toDelete, null) { outcome ->
                    if (outcome != ProposalActionOutcome.InlineError) {
                        deletingProposal = null
                    }
                }
            },
        )
    }

    val toReject = rejectingProposal
    if (toReject != null) {
        RejectProposalDialog(
            isSubmitting = toReject.id in decidingIds,
            errorMessage = actionErrorMessage,
            onDismiss = {
                rejectingProposal = null
                onDismissActionError()
            },
            onConfirm = { reason ->
                onReject(toReject, reason) { outcome ->
                    if (outcome != ProposalActionOutcome.InlineError) {
                        rejectingProposal = null
                    }
                }
            },
        )
    }
}

@Composable
private fun ActionErrorCard(
    message: String,
    onDismiss: () -> Unit,
) {
    val colors = KoineTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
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
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = colors.dangerInk,
                modifier = Modifier.weight(1f),
            )
            IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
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

@Composable
private fun ProposalsEmptyCard() {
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
                    imageVector = Icons.Outlined.HowToVote,
                    contentDescription = null,
                    tint = colors.brandInk,
                    modifier = Modifier.size(26.dp),
                )
            }
            Text(
                text = stringResource(R.string.proposals_empty_title),
                style = MaterialTheme.typography.titleLarge,
                textAlign = TextAlign.Center,
            )
            Text(
                text = stringResource(R.string.proposals_empty_body),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.mutedForeground,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@Composable
private fun OpenProposalCard(
    proposal: Proposal,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    isSubmitting: Boolean,
    onApprove: () -> Unit,
    onEdit: () -> Unit,
    onReject: () -> Unit,
) {
    val colors = KoineTheme.colors
    val namespace = proposalNamespace(proposal)
    val proposer = displayAgentName(namespace, proposal.agent, cards)
    val isDeleteGroup = proposal.items.any { it.kind == "delete_group" }
    val hasOthers = proposal.items.any { it.others }
    val hasBlocked = proposal.items.any { ProposalLogic.itemProblem(it) != null }
    val canApprove = ProposalLogic.canApproveAsIs(proposal) && !isSubmitting
    val canEdit = ProposalEditLogic.isEditable(proposal) && !isSubmitting

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("proposal_card_${proposal.id}"),
        shape = RoundedCornerShape(18.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = if (isDeleteGroup || proposal.outOfDate) colors.dangerBorder else colors.border,
        ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            // Header: proposer + timestamps + out_of_date badge
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = proposer,
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    val timeLine = buildString {
                        val created = formatProposalTime(proposal.createdAt)
                        if (created.isNotEmpty()) append(created)
                        val expires = formatProposalTime(proposal.expiresAt)
                        if (expires.isNotEmpty()) {
                            if (isNotEmpty()) append(" · ")
                            append(stringResource(R.string.proposals_waits_until, expires))
                        }
                    }
                    if (timeLine.isNotEmpty()) {
                        Text(
                            text = timeLine,
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.mutedForeground,
                        )
                    }
                }
                if (proposal.outOfDate) {
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = colors.dangerSoft,
                        border = BorderStroke(1.dp, colors.dangerBorder),
                    ) {
                        Text(
                            text = stringResource(R.string.proposals_out_of_date_badge),
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.dangerInk,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                        )
                    }
                }
            }

            // Full reason as plain text
            if (proposal.reason.isNotEmpty()) {
                ProposalPlainText(
                    text = proposal.reason,
                    style = MaterialTheme.typography.bodyMedium,
                )
                InvisibleCharactersBanner(text = proposal.reason)
            }

            if (hasOthers) {
                ProposalWarningBanner(
                    text = stringResource(R.string.proposals_warn_others, proposer),
                )
            }

            if (proposal.outOfDate) {
                ProposalWarningBanner(
                    text = stringResource(
                        if (isDeleteGroup || hasBlocked) {
                            R.string.proposals_warn_out_of_date_blocked
                        } else {
                            R.string.proposals_warn_out_of_date
                        },
                    ),
                )
            }

            // Items
            proposal.items.forEach { item ->
                ProposalItemSection(
                    namespace = namespace,
                    item = item,
                    cards = cards,
                    groups = groups,
                )
            }

            // Actions (no bulk approve, no swipe, disabled while submitting)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = onReject,
                    enabled = !isSubmitting,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.testTag("proposal_reject_${proposal.id}"),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Text(stringResource(R.string.proposals_action_reject))
                }

                if (!isDeleteGroup) {
                    OutlinedButton(
                        onClick = onEdit,
                        enabled = canEdit,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier.testTag("proposal_edit_${proposal.id}"),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                    ) {
                        Text(stringResource(R.string.proposals_action_edit))
                    }
                }

                Spacer(Modifier.weight(1f))

                Button(
                    onClick = onApprove,
                    enabled = canApprove,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.testTag("proposal_approve_${proposal.id}"),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = if (isDeleteGroup) colors.danger else colors.brand,
                    ),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
                ) {
                    if (isSubmitting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                    } else {
                        Text(
                            text = stringResource(
                                if (isDeleteGroup) {
                                    R.string.proposals_action_delete_group
                                } else {
                                    R.string.proposals_action_approve
                                },
                            ),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ProposalItemSection(
    namespace: String,
    item: ProposalItem,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
) {
    val colors = KoineTheme.colors
    val isDelete = item.kind == "delete_group"
    val title = changeTitle(
        namespace = namespace,
        kind = item.kind,
        agent = item.agent,
        role = item.role,
        group = item.group,
        cards = cards,
        groups = groups,
    )

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = if (isDelete) colors.dangerSoft else colors.cardSubtle,
        border = BorderStroke(1.dp, if (isDelete) colors.dangerBorder else colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                if (item.others) {
                    val flagLabel = when (item.kind) {
                        "set_role" -> stringResource(R.string.proposals_flag_another_agent)
                        "create_group" -> stringResource(R.string.proposals_flag_other_agents)
                        else -> stringResource(R.string.proposals_flag_not_in_group)
                    }
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = colors.amberSoft,
                        border = BorderStroke(1.dp, colors.amberBorder),
                    ) {
                        Text(
                            text = flagLabel,
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.amberInk,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }

            if (!ProposalLogic.isKnownKind(item.kind)) {
                ProposalWarningBanner(
                    text = stringResource(R.string.proposals_warn_unknown_kind, item.kind),
                    isDanger = true,
                )
            }

            val problem = ProposalLogic.itemProblem(item)
            if (problem != null) {
                ProposalWarningBanner(
                    text = stringResource(R.string.proposals_warn_problem, problem),
                    isDanger = true,
                )
            }

            when (item.kind) {
                "set_role" -> TextChangeComparison(
                    beforeText = item.before.role,
                    nowText = item.now.role.orEmpty(),
                    proposedText = item.role,
                    outOfDate = item.outOfDate,
                )
                "describe_group" -> TextChangeComparison(
                    beforeText = item.before.description,
                    nowText = item.now.description.orEmpty(),
                    proposedText = item.description,
                    outOfDate = item.outOfDate,
                )
                "create_group" -> {
                    TextChangeComparison(
                        beforeText = null,
                        nowText = "",
                        proposedText = item.description,
                        outOfDate = item.outOfDate,
                    )
                    ProposalFactRow(
                        label = stringResource(R.string.proposals_label_members),
                        value = formatMemberList(namespace, item.members, cards),
                    )
                }
                "rename_group" -> TextChangeComparison(
                    beforeText = item.before.shownName,
                    nowText = item.now.shownName.orEmpty(),
                    proposedText = item.shownName,
                    outOfDate = item.outOfDate,
                )
                "add_norm" -> {
                    ProposalStateBox(
                        label = stringResource(R.string.proposals_norm_new),
                        text = item.text,
                    )
                    InvisibleCharactersBanner(text = item.text)
                }
                "reword_norm" -> TextChangeComparison(
                    beforeText = item.before.norm,
                    nowText = item.now.norm.orEmpty(),
                    proposedText = item.text,
                    outOfDate = item.outOfDate,
                )
                "remove_norm" -> {
                    if (item.outOfDate && item.before.norm != null && item.before.norm != item.now.norm) {
                        ProposalWarningBanner(text = stringResource(R.string.proposals_warn_item_edited))
                    }
                    ProposalStateBox(
                        label = stringResource(R.string.proposals_norm_deleted),
                        text = item.now.norm.orEmpty(),
                    )
                    InvisibleCharactersBanner(text = item.now.norm.orEmpty())
                }
                "add_members", "remove_members" -> {
                    val nowMembers = item.now.members.orEmpty()
                    ProposalFactRow(
                        label = stringResource(R.string.proposals_state_now),
                        value = formatMemberList(namespace, nowMembers, cards),
                    )
                    ProposalFactRow(
                        label = stringResource(
                            if (item.kind == "add_members") {
                                R.string.proposals_label_new_members
                            } else {
                                R.string.proposals_label_leaving_members
                            },
                        ),
                        value = formatMemberList(namespace, item.members, cards),
                    )
                }
                "delete_group" -> {
                    Text(
                        text = stringResource(R.string.proposals_delete_warning),
                        style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                        color = colors.dangerInk,
                    )
                    ProposalFactRow(
                        label = stringResource(R.string.proposals_label_members),
                        value = formatMemberList(namespace, item.now.members.orEmpty(), cards),
                    )
                    val coord = item.now.coordinator
                    if (!coord.isNullOrBlank()) {
                        ProposalFactRow(
                            label = stringResource(R.string.proposals_label_coordinator),
                            value = displayAgentName(namespace, coord, cards),
                        )
                    }
                    val sub = item.now.substitute
                    if (!sub.isNullOrBlank()) {
                        ProposalFactRow(
                            label = stringResource(R.string.proposals_label_substitute),
                            value = displayAgentName(namespace, sub, cards),
                        )
                    }
                    val openTasks = item.now.openTasks.orEmpty()
                    ProposalFactRow(
                        label = stringResource(R.string.proposals_label_open_tasks),
                        value = if (openTasks.isEmpty()) {
                            stringResource(R.string.proposals_none)
                        } else {
                            openTasks.joinToString(", ") { it.title.ifBlank { it.id } }
                        },
                    )
                    val desc = item.now.description.orEmpty()
                    if (desc.isNotEmpty()) {
                        ProposalStateBox(
                            label = stringResource(R.string.proposals_state_now),
                            text = desc,
                        )
                    }
                }
            }
            OtherNorms(item)
        }
    }
}

@Composable
private fun TextChangeComparison(
    beforeText: String?,
    nowText: String,
    proposedText: String,
    outOfDate: Boolean,
) {
    if (outOfDate && beforeText != null && beforeText != nowText) {
        ProposalWarningBanner(
            text = stringResource(R.string.proposals_warn_item_edited),
        )
    }
    ProposalStateBox(
        label = stringResource(R.string.proposals_state_now),
        text = nowText,
    )
    ProposalStateBox(
        label = stringResource(R.string.proposals_state_proposed),
        text = proposedText,
    )
    InvisibleCharactersBanner(text = proposedText)
}

@Composable
private fun ProposalStateBox(
    label: String,
    text: String,
) {
    val colors = KoineTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = colors.mutedForeground,
        )
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(8.dp),
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
        ) {
            ProposalPlainText(
                text = text,
                emptyPlaceholder = stringResource(R.string.proposals_empty_value),
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(10.dp),
            )
        }
    }
}

@Composable
private fun ProposalFactRow(
    label: String,
    value: String,
) {
    val colors = KoineTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = "$label:",
            style = MaterialTheme.typography.labelMedium,
            color = colors.mutedForeground,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun formatMemberList(
    namespace: String,
    members: List<String>,
    cards: Map<String, AgentCard>,
): String = if (members.isEmpty()) {
    stringResource(R.string.proposals_nobody)
} else {
    members.joinToString(", ") { displayAgentName(namespace, it, cards) }
}

@Composable
private fun DeleteGroupConfirmDialog(
    proposal: Proposal,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    isSubmitting: Boolean,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = KoineTheme.colors
    val namespace = proposalNamespace(proposal)
    val item = proposal.items.firstOrNull { it.kind == "delete_group" } ?: return
    val groupLabel = displayGroupName(namespace, item.group, groups)
    val members = item.now.members.orEmpty()
    val openTasks = item.now.openTasks.orEmpty()

    AlertDialog(
        onDismissRequest = { if (!isSubmitting) onDismiss() },
        title = {
            Text(
                text = stringResource(R.string.proposals_delete_confirm_title, groupLabel),
                style = MaterialTheme.typography.titleLarge,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!errorMessage.isNullOrBlank()) {
                    ProposalWarningBanner(
                        text = errorMessage,
                        isDanger = true,
                        modifier = Modifier.testTag("delete_group_dialog_error"),
                    )
                }
                Text(
                    text = stringResource(R.string.proposals_delete_confirm_body),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.dangerInk,
                )
                ProposalFactRow(
                    label = stringResource(R.string.proposals_label_members),
                    value = formatMemberList(namespace, members, cards),
                )
                ProposalFactRow(
                    label = stringResource(R.string.proposals_label_open_tasks),
                    value = if (openTasks.isEmpty()) {
                        stringResource(R.string.proposals_none)
                    } else {
                        openTasks.joinToString(", ") { it.title.ifBlank { it.id } }
                    },
                )
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = !isSubmitting,
                modifier = Modifier.testTag("delete_group_confirm_btn"),
                colors = ButtonDefaults.buttonColors(containerColor = colors.danger),
            ) {
                Text(stringResource(R.string.proposals_action_delete_group))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !isSubmitting) {
                Text(stringResource(R.string.action_cancel))
            }
        },
    )
}

@Composable
private fun RejectProposalDialog(
    isSubmitting: Boolean,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val colors = KoineTheme.colors
    var reason by rememberSaveable { mutableStateOf("") }
    val trimmedLength = ProposalLogic.trimmedUtf16Length(reason)
    val overLimit = !ProposalLogic.fitsRejectReason(reason)

    AlertDialog(
        onDismissRequest = { if (!isSubmitting) onDismiss() },
        title = {
            Text(
                text = stringResource(R.string.proposals_reject_title),
                style = MaterialTheme.typography.titleLarge,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!errorMessage.isNullOrBlank()) {
                    ProposalWarningBanner(
                        text = errorMessage,
                        isDanger = true,
                        modifier = Modifier.testTag("reject_dialog_error"),
                    )
                }
                Text(
                    text = stringResource(R.string.proposals_reject_body),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.mutedForeground,
                )
                OutlinedTextField(
                    value = reason,
                    onValueChange = { reason = it },
                    enabled = !isSubmitting,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("reject_reason_input"),
                    placeholder = { Text(stringResource(R.string.proposals_reject_placeholder)) },
                    minLines = 2,
                    isError = overLimit,
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                    ),
                )
                Text(
                    text = stringResource(
                        R.string.proposals_length_chars,
                        trimmedLength,
                        ProposalLogic.MAX_REJECT_REASON_UTF16,
                    ),
                    style = MaterialTheme.typography.labelSmall,
                    color = if (overLimit) colors.dangerInk else colors.mutedForeground,
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onConfirm(reason) },
                enabled = !isSubmitting && !overLimit,
                modifier = Modifier.testTag("reject_confirm_btn"),
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
            ) {
                Text(stringResource(R.string.proposals_action_reject))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !isSubmitting) {
                Text(stringResource(R.string.action_cancel))
            }
        },
    )
}

@Composable
private fun DecidedProposalCard(
    proposal: Proposal,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
) {
    val colors = KoineTheme.colors
    val namespace = proposalNamespace(proposal)
    val proposer = displayAgentName(namespace, proposal.agent, cards)
    val approved = proposal.state == "approved"
    val stateLabel = when {
        approved && proposal.edited != null -> stringResource(R.string.proposals_state_approved_edited)
        approved -> stringResource(R.string.proposals_state_approved)
        else -> stringResource(R.string.proposals_state_rejected)
    }

    val summary = if (proposal.edited != null) {
        proposal.edited.map { change ->
            changeTitle(
                namespace = namespace,
                kind = change.kind,
                agent = change.agent.orEmpty(),
                role = change.role.orEmpty(),
                group = change.group.orEmpty(),
                cards = cards,
                groups = groups,
            )
        }.joinToString(" · ")
    } else {
        proposal.items.map { item ->
            changeTitle(
                namespace = namespace,
                kind = item.kind,
                agent = item.agent,
                role = item.role,
                group = item.group,
                cards = cards,
                groups = groups,
            )
        }.joinToString(" · ")
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = if (approved) colors.brandSoft else colors.cardSubtle,
                    border = BorderStroke(1.dp, if (approved) colors.brand else colors.border),
                ) {
                    Text(
                        text = stateLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = if (approved) colors.brandInk else colors.mutedForeground,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
                Text(
                    text = summary,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
            }
            val meta = buildString {
                append(proposer)
                if (!proposal.decidedBy.isNullOrBlank()) {
                    append(" · ")
                    append(proposal.decidedBy)
                }
                val whenStr = formatProposalTime(proposal.decidedAt)
                if (whenStr.isNotEmpty()) {
                    append(", ")
                    append(whenStr)
                }
            }
            Text(
                text = meta,
                style = MaterialTheme.typography.labelSmall,
                color = colors.mutedForeground,
            )
            val note = proposal.note
            if (!note.isNullOrBlank()) {
                ProposalPlainText(
                    text = note,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }
}
