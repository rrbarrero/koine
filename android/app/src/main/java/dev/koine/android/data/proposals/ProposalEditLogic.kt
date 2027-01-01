package dev.koine.android.data.proposals

import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.norms.NormLogic
import kotlinx.serialization.Serializable

/**
 * Editable copy of one item in a proposal. Members may only be unchecked
 * (removed from [original.members]), never added, and unknown kinds stay
 * marked [keep] = true initially so they are never silently dropped.
 */
@Serializable
data class EditableProposalItem(
    val index: Int,
    val original: ProposalItem,
    val keep: Boolean,
    val role: String = original.role,
    val description: String = original.description,
    val shownName: String = original.shownName,
    val members: List<String> = original.members,
    val text: String = original.text,
) {
    val isKnownKind: Boolean get() = ProposalLogic.isKnownKind(original.kind)

    fun toProposalItem(): ProposalItem = original.copy(
        role = role,
        description = description,
        shownName = shownName,
        members = members,
        text = text,
    )

    fun textFieldValue(): String? = when (original.kind) {
        "set_role" -> role
        "describe_group", "create_group" -> description
        "rename_group" -> shownName
        "add_norm", "reword_norm" -> text
        else -> null
    }

    val isNormText: Boolean get() = original.kind == "add_norm" || original.kind == "reword_norm"

    /** [maxNormLength] comes from koined; without it, koined is the one to refuse a long norm. */
    fun textFitsLimit(maxNormLength: Int? = null): Boolean {
        val text = textFieldValue() ?: return true
        if (isNormText) return text.isNotBlank() && text.trim().length <= (maxNormLength ?: Int.MAX_VALUE)
        return ProposalLogic.fitsChangeText(original.kind, text)
    }
}

@Serializable
data class ProposalEditDraft(
    val proposalId: String,
    val baseVersion: String,
    val items: List<EditableProposalItem>,
    val maxNormLength: Int? = null,
) {
    val keptItems: List<EditableProposalItem>
        get() = items.filter { it.keep }

    val hasKeptUnknownKind: Boolean
        get() = keptItems.any { !it.isKnownKind }

    val allKeptTextsFit: Boolean
        get() = keptItems.all { it.textFitsLimit(maxNormLength) }

    fun toApprovedChanges(): List<ProposalChange>? =
        ProposalLogic.changesOf(keptItems.map { it.toProposalItem() })

    val canApprove: Boolean
        get() {
            if (keptItems.isEmpty() || hasKeptUnknownKind || !allKeptTextsFit) return false
            return ProposalLogic.canApproveEdited(toApprovedChanges())
        }
}

object ProposalEditLogic {

    fun isEditable(proposal: Proposal): Boolean =
        proposal.items.isNotEmpty() && proposal.items.none { it.kind == "delete_group" }

    fun startDraft(proposal: Proposal, maxNormLength: Int? = null): ProposalEditDraft = ProposalEditDraft(
        maxNormLength = maxNormLength,
        proposalId = proposal.id,
        baseVersion = proposal.version,
        items = proposal.items.mapIndexed { idx, item ->
            EditableProposalItem(
                index = idx,
                original = item,
                // Keep unknown kinds checked so the operator must remove them explicitly.
                keep = !ProposalLogic.isKnownKind(item.kind) || ProposalLogic.itemProblem(item) == null,
            )
        },
    )

    fun hasUnsavedChanges(proposal: Proposal, draft: ProposalEditDraft): Boolean {
        val baseline = startDraft(proposal)
        if (draft.items.size != baseline.items.size) return true
        return draft.items.zip(baseline.items).any { (cur, base) ->
            cur.keep != base.keep ||
                cur.role != base.role ||
                cur.description != base.description ||
                cur.shownName != base.shownName ||
                cur.members != base.members ||
                cur.text != base.text
        }
    }

    /**
     * Rebases an in-progress [draft] onto a newer server [latest] proposal:
     * updates [ProposalEditDraft.baseVersion] and each item's `original` (so
     * "How it is now" reflects the latest server state) while preserving the
     * operator's edited texts, `keep` selections, and member removals.
     */
    fun rebaseDraft(draft: ProposalEditDraft, latest: Proposal): ProposalEditDraft {
        val remainingOld = draft.items.toMutableList()
        val rebasedItems = latest.items.mapIndexed { idx, latestItem ->
            val matchIdx = remainingOld.indexOfFirst { old ->
                old.original.kind == latestItem.kind &&
                    old.original.agent == latestItem.agent &&
                    old.original.group == latestItem.group &&
                    old.original.norm == latestItem.norm &&
                    // A group may get several new norms at once: their words tell them apart.
                    old.original.text == latestItem.text
            }
            if (matchIdx >= 0) {
                val old = remainingOld.removeAt(matchIdx)
                // Preserve operator removals while never adding members absent from latestItem.
                val preservedMembers = latestItem.members.filter { it in old.members }
                EditableProposalItem(
                    index = idx,
                    original = latestItem,
                    keep = old.keep,
                    role = old.role,
                    description = old.description,
                    shownName = old.shownName,
                    members = preservedMembers,
                    text = old.text,
                )
            } else {
                EditableProposalItem(
                    index = idx,
                    original = latestItem,
                    keep = !ProposalLogic.isKnownKind(latestItem.kind) || ProposalLogic.itemProblem(latestItem) == null,
                )
            }
        }
        return ProposalEditDraft(
            proposalId = latest.id,
            baseVersion = latest.version,
            items = rebasedItems,
            maxNormLength = draft.maxNormLength,
        )
    }

    fun toggleKeep(draft: ProposalEditDraft, index: Int, keep: Boolean): ProposalEditDraft =
        draft.copy(
            items = draft.items.map { item ->
                if (item.index == index) item.copy(keep = keep) else item
            },
        )

    fun updateText(draft: ProposalEditDraft, index: Int, value: String): ProposalEditDraft =
        draft.copy(
            items = draft.items.map { item ->
                if (item.index != index) {
                    item
                } else {
                    when (item.original.kind) {
                        "set_role" -> item.copy(role = value)
                        "describe_group", "create_group" -> item.copy(description = value)
                        "rename_group" -> item.copy(shownName = value)
                        "add_norm", "reword_norm" -> item.copy(text = NormLogic.oneLine(value))
                        else -> item
                    }
                }
            },
        )

    /**
     * Toggles [member] within [original.members]. Any member not present in
     * [original.members] is ignored so editing can only remove, never add.
     */
    fun toggleMember(
        draft: ProposalEditDraft,
        index: Int,
        member: String,
        included: Boolean,
    ): ProposalEditDraft = draft.copy(
        items = draft.items.map { item ->
            if (item.index != index || member !in item.original.members) {
                item
            } else {
                val updated = item.original.members.filter { m ->
                    if (m == member) included else m in item.members
                }
                item.copy(members = updated)
            }
        },
    )
}
