package dev.koine.android.ui.norms

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.Norm
import dev.koine.android.data.model.NormsOverview
import dev.koine.android.data.norms.NormChange
import dev.koine.android.data.norms.NormDraft
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.data.norms.NormTextProblem
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.proposals.InvisibleCharactersBanner
import dev.koine.android.ui.proposals.ProposalPlainText
import dev.koine.android.ui.proposals.ProposalWarningBanner
import dev.koine.android.ui.theme.KoineTheme
import kotlinx.coroutines.delay

/** What was done, or why not, and the change that takes it back. */
data class NormNotice(val text: String, val undo: NormChange? = null, val isError: Boolean = false)

/** The norms and what can be done with them, the same wherever they show. */
class NormActions(
    /** Null with an older koined: nothing about norms is shown. */
    val overview: NormsOverview? = null,
    val busy: Boolean = false,
    val notice: NormNotice? = null,
    /** The groups the words of a message could become a norm of. */
    val groupsFor: (ChatMessage) -> List<String> = { emptyList() },
    val onOpen: (NormDraft) -> Unit = {},
    val onChange: (NormChange) -> Unit = {},
    val onDismissNotice: () -> Unit = {},
)

val LocalNormActions = staticCompositionLocalOf { NormActions() }

/** The norms of one group, whole. A tap opens one to change or delete it. */
@Composable
fun GroupNormsSection(group: GroupInfo, cards: Map<String, AgentCard>) {
    val actions = LocalNormActions.current
    val overview = actions.overview ?: return
    val colors = KoineTheme.colors
    val norms = overview.of(group.id)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.testTag("group_norms")) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = stringResource(R.string.norms_title_count, norms.size, overview.maxNorms),
                style = MaterialTheme.typography.titleSmall,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            TextButton(
                onClick = { actions.onOpen(NormDraft(listOf(group.id))) },
                enabled = !actions.busy,
                modifier = Modifier.testTag("norm_add"),
            ) {
                Icon(Icons.Outlined.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(stringResource(R.string.norms_add), modifier = Modifier.padding(start = 6.dp))
            }
        }
        if (norms.isEmpty()) {
            Text(
                text = stringResource(R.string.norms_none),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )
        }
        norms.forEach { NormRow(it) { actions.onOpen(NormDraft(listOf(group.id), it)) } }
        val without = NormLogic.membersWithout(group, cards)
        if (norms.isNotEmpty() && without.isNotEmpty()) {
            Text(
                text = stringResource(R.string.norms_members_without, without.joinToString(", ") { it.displayName }),
                style = MaterialTheme.typography.bodySmall,
                color = colors.dangerInk,
                modifier = Modifier.testTag("norms_members_without"),
            )
        }
    }
}

@Composable
private fun NormRow(norm: Norm, onClick: () -> Unit) {
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.cardSubtle,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .clickable(
                onClickLabel = stringResource(R.string.norms_edit_title),
                role = Role.Button,
                onClick = onClick,
            )
            .testTag("norm_${norm.id}"),
    ) {
        Row(
            modifier = Modifier.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            ProposalPlainText(text = norm.text, modifier = Modifier.weight(1f))
            Icon(
                Icons.Outlined.Edit,
                contentDescription = null,
                tint = colors.mutedForeground,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

/** The norms nobody has confirmed for a while: read whole, then kept all at once. */
@Composable
fun NormsReviewCard(groups: List<GroupInfo>) {
    val actions = LocalNormActions.current
    val overview = actions.overview ?: return
    val review = NormLogic.toReview(overview)
    if (review.isEmpty()) return
    val all = review.flatMap { it.second }
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.amberBorder),
        modifier = Modifier.fillMaxWidth().testTag("norms_review"),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = stringResource(R.string.norms_review_title, all.size),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = stringResource(R.string.norms_review_hint, overview.staleDays),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )
            review.forEach { (group, norms) ->
                Text(
                    text = groupName(group, groups),
                    style = MaterialTheme.typography.labelLarge,
                    modifier = Modifier.padding(top = 4.dp),
                )
                norms.forEach { NormRow(it) { actions.onOpen(NormDraft(listOf(group), it)) } }
            }
            Button(
                onClick = { actions.onChange(NormChange.Keep(all)) },
                enabled = !actions.busy,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                modifier = Modifier.align(Alignment.End).testTag("norms_keep_all"),
            ) {
                Text(
                    if (all.size == 1) {
                        stringResource(R.string.norms_keep_one)
                    } else {
                        stringResource(R.string.norms_keep_all, all.size)
                    },
                )
            }
        }
    }
}

private fun groupName(id: String, groups: List<GroupInfo>): String =
    groups.find { it.id == id }?.displayName ?: id.substringAfter(':')

/** What was done, with its undo. It stays longer for whoever needs more time to reach it. */
@Composable
fun NormNoticeBar(modifier: Modifier = Modifier) {
    val actions = LocalNormActions.current
    val notice = actions.notice ?: return
    val colors = KoineTheme.colors
    val accessibility = LocalAccessibilityManager.current
    LaunchedEffect(notice) {
        if (!notice.isError) {
            delay(
                accessibility?.calculateRecommendedTimeoutMillis(NOTICE_MS, containsText = true, containsControls = true)
                    ?: NOTICE_MS,
            )
            actions.onDismissNotice()
        }
    }
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = if (notice.isError) colors.dangerSoft else colors.brandSoft,
        contentColor = if (notice.isError) colors.dangerInk else colors.brandInk,
        border = BorderStroke(1.dp, if (notice.isError) colors.dangerBorder else colors.border),
        modifier = modifier
            .fillMaxWidth()
            .testTag("norm_notice")
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Row(modifier = Modifier.padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = notice.text,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f).padding(vertical = 10.dp),
            )
            if (notice.undo != null) {
                TextButton(
                    onClick = { actions.onChange(notice.undo) },
                    enabled = !actions.busy,
                    modifier = Modifier.testTag("norm_undo"),
                    colors = ButtonDefaults.textButtonColors(contentColor = LocalContentColor.current),
                ) { Text(stringResource(R.string.norms_undo)) }
            }
            IconButton(onClick = actions.onDismissNotice) {
                Icon(
                    Icons.Outlined.Close,
                    contentDescription = stringResource(R.string.quotas_close),
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

private const val NOTICE_MS = 12_000L

/** The form of a norm: a new one, or one to change, keep or delete. */
@Composable
fun NormEditorDialog(
    draft: NormDraft,
    groups: List<GroupInfo>,
    cards: Map<String, AgentCard>,
    onDismiss: () -> Unit,
) {
    val actions = LocalNormActions.current
    val overview = actions.overview ?: return
    val colors = KoineTheme.colors
    val norm = draft.norm
    val key = norm?.id ?: draft.source.orEmpty()
    var text by rememberSaveable(key) { mutableStateOf(draft.text) }
    var group by rememberSaveable(key) { mutableStateOf(draft.groups.first()) }
    var replaced by rememberSaveable(key, group) { mutableStateOf<String?>(null) }

    val current = overview.of(group)
    val now = norm?.let { n -> current.find { it.id == n.id } }
    val gone = norm != null && now == null
    val full = norm == null && current.size >= overview.maxNorms
    val replaces = replaced?.takeIf { id -> full && current.any { it.id == id } }
    val length = NormLogic.oneLine(text).trim().length
    val problem = NormLogic.problemOf(text, overview, group, norm?.id ?: replaces)
    val unchanged = norm != null && NormLogic.oneLine(text).trim() == norm.text
    val canSave = !actions.busy && problem == null && !gone && (!full || replaces != null)

    AlertDialog(
        onDismissRequest = { if (!actions.busy) onDismiss() },
        modifier = Modifier.testTag("norm_editor"),
        title = { Text(stringResource(if (norm == null) R.string.norms_new_title else R.string.norms_edit_title)) },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                actions.notice?.takeIf { it.isError }?.let { ProposalWarningBanner(text = it.text, isDanger = true) }
                if (gone) {
                    ProposalWarningBanner(text = stringResource(R.string.norms_gone), isDanger = true)
                } else if (now != null && norm != null && now.text != norm.text) {
                    ProposalWarningBanner(text = stringResource(R.string.norms_changed_meanwhile))
                    ProposalPlainText(text = now.text, style = MaterialTheme.typography.bodySmall)
                }
                if (draft.groups.size > 1) {
                    Text(stringResource(R.string.norms_which_group), style = MaterialTheme.typography.labelLarge)
                    draft.groups.forEach { id ->
                        Choice(id == group, "norm_group_$id", onClick = { group = id }) {
                            Text(
                                text = groupName(id, groups),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                    }
                } else {
                    Text(
                        text = stringResource(R.string.norms_for_group, groupName(group, groups)),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                    )
                }
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = NormLogic.oneLine(it) },
                    enabled = !actions.busy,
                    label = { Text(stringResource(R.string.norms_field)) },
                    isError = problem == NormTextProblem.TooLong || problem == NormTextProblem.Repeated,
                    minLines = 2,
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                    ),
                    modifier = Modifier.fillMaxWidth().testTag("norm_text"),
                )
                Text(
                    text = stringResource(R.string.proposals_length_chars, length, overview.maxLength),
                    style = MaterialTheme.typography.labelSmall,
                    color = if (length > overview.maxLength) colors.dangerInk else colors.mutedForeground,
                )
                when (problem) {
                    NormTextProblem.TooLong -> R.string.norms_too_long
                    NormTextProblem.Repeated -> R.string.norms_repeated
                    else -> null
                }?.let {
                    Text(stringResource(it), style = MaterialTheme.typography.bodySmall, color = colors.dangerInk)
                }
                InvisibleCharactersBanner(
                    text = text,
                    onRemoveInvisible = { text = ProposalLogic.withoutInvisible(text) },
                )
                draft.fromAgent?.let { author ->
                    Text(
                        text = stringResource(
                            R.string.norms_from_agent,
                            cards[author]?.displayName ?: author.substringAfter(':'),
                        ),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                    )
                }
                if (full) {
                    Text(
                        text = stringResource(R.string.norms_full, overview.maxNorms),
                        style = MaterialTheme.typography.labelLarge,
                    )
                    current.forEach { old ->
                        Choice(old.id == replaces, "norm_replace_${old.id}", onClick = { replaced = old.id }) {
                            ProposalPlainText(text = old.text)
                        }
                    }
                }
                if (norm != null && !gone) {
                    TextButton(
                        onClick = { actions.onChange(NormChange.Delete(norm.id)) },
                        enabled = !actions.busy,
                        colors = ButtonDefaults.textButtonColors(contentColor = colors.dangerInk),
                        modifier = Modifier.testTag("norm_delete"),
                    ) { Text(stringResource(R.string.norms_delete)) }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { actions.onChange(NormLogic.changeOf(draft, text, group, replaces)) },
                enabled = canSave,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                modifier = Modifier.testTag("norm_save"),
            ) {
                if (actions.busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                } else {
                    Text(stringResource(if (unchanged) R.string.norms_keep_one else R.string.norms_save))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !actions.busy) { Text(stringResource(R.string.approvals_cancel)) }
        },
    )
}

@Composable
private fun Choice(selected: Boolean, tag: String, onClick: () -> Unit, content: @Composable () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        RadioButton(selected = selected, onClick = null)
        content()
    }
}
