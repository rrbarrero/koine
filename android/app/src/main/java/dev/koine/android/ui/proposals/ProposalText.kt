package dev.koine.android.ui.proposals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private val PROPOSAL_TIME_FORMATTER: DateTimeFormatter =
    DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm").withZone(ZoneId.systemDefault())

internal fun formatProposalTime(iso: String?): String {
    if (iso.isNullOrBlank()) return ""
    return runCatching {
        PROPOSAL_TIME_FORMATTER.format(Instant.parse(iso))
    }.getOrDefault(iso)
}

internal fun proposalNamespace(proposal: Proposal): String =
    proposal.agent.substringBefore(':', "default")

internal fun displayAgentName(
    namespace: String,
    rawAgent: String,
    cards: Map<String, AgentCard>,
): String {
    val identity = if (':' in rawAgent) rawAgent else "$namespace:$rawAgent"
    val shortId = identity.substringAfter(':', identity)
    val alias = cards[identity]?.alias?.trim()?.takeIf { it.isNotEmpty() }
    return if (alias != null && alias != shortId) "$alias ($shortId)" else shortId
}

internal fun displayGroupName(
    namespace: String,
    groupName: String,
    groups: List<GroupInfo>,
): String {
    val match = groups.find { it.namespace == namespace && it.name == groupName }
        ?: groups.find { it.id == "$namespace:$groupName" || it.name == groupName }
    return match?.displayName ?: groupName
}

@Composable
internal fun changeTitle(
    namespace: String,
    kind: String,
    agent: String,
    role: String,
    group: String,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
): String {
    val agentLabel = displayAgentName(namespace, agent, cards)
    val groupLabel = displayGroupName(namespace, group, groups)
    return when (kind) {
        "set_role" -> if (role.isBlank()) {
            stringResource(R.string.proposals_change_remove_role, agentLabel)
        } else {
            stringResource(R.string.proposals_change_set_role, agentLabel)
        }
        "describe_group" -> stringResource(R.string.proposals_change_describe_group, groupLabel)
        "create_group" -> stringResource(R.string.proposals_change_create_group, group)
        "rename_group" -> stringResource(R.string.proposals_change_rename_group, groupLabel)
        "add_members" -> stringResource(R.string.proposals_change_add_members, groupLabel)
        "remove_members" -> stringResource(R.string.proposals_change_remove_members, groupLabel)
        "delete_group" -> stringResource(R.string.proposals_change_delete_group, groupLabel)
        "add_norm" -> stringResource(R.string.proposals_change_add_norm, groupLabel)
        "reword_norm" -> stringResource(R.string.proposals_change_reword_norm, groupLabel)
        "remove_norm" -> stringResource(R.string.proposals_change_remove_norm, groupLabel)
        else -> stringResource(R.string.proposals_change_unknown, kind)
    }
}

/**
 * Renders full plain text (never Markdown), highlighting every invisible or
 * control character inline with its Unicode code point.
 */
@Composable
fun ProposalPlainText(
    text: String,
    modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodyMedium,
    emptyPlaceholder: String? = null,
) {
    val colors = KoineTheme.colors
    if (text.isEmpty() && emptyPlaceholder != null) {
        Text(
            text = emptyPlaceholder,
            style = style,
            color = colors.mutedForeground,
            modifier = modifier,
        )
        return
    }
    val pieces = remember(text) { ProposalLogic.visiblePieces(text) }
    val annotated = remember(pieces, colors.amberSoft, colors.amberInk) {
        buildAnnotatedString {
            for (piece in pieces) {
                when (piece) {
                    is ProposalLogic.TextPiece.Plain -> append(piece.text)
                    is ProposalLogic.TextPiece.Invisible -> {
                        withStyle(
                            SpanStyle(
                                background = colors.amberSoft,
                                color = colors.amberInk,
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.SemiBold,
                            ),
                        ) {
                            append(" ${piece.code} ")
                        }
                    }
                }
            }
        }
    }
    Text(
        text = annotated,
        style = style,
        color = MaterialTheme.colorScheme.onSurface,
        modifier = modifier,
    )
}

@Composable
fun ProposalWarningBanner(
    text: String,
    modifier: Modifier = Modifier,
    isDanger: Boolean = false,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val colors = KoineTheme.colors
    val bg = if (isDanger) colors.dangerSoft else colors.amberSoft
    val border = if (isDanger) colors.dangerBorder else colors.amberBorder
    val ink = if (isDanger) colors.dangerInk else colors.amberInk

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(10.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.WarningAmber,
                    contentDescription = null,
                    tint = ink,
                    modifier = Modifier
                        .padding(top = 1.dp)
                        .size(16.dp),
                )
                Text(
                    text = text,
                    style = MaterialTheme.typography.bodySmall,
                    color = ink,
                    modifier = Modifier.weight(1f),
                )
            }
            if (actionLabel != null && onAction != null) {
                OutlinedButton(
                    onClick = onAction,
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, border),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                ) {
                    Text(
                        text = actionLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = ink,
                    )
                }
            }
        }
    }
}

@Composable
fun InvisibleCharactersBanner(
    text: String,
    onRemoveInvisible: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val count = remember(text) { ProposalLogic.invisibleCount(text) }
    if (count == 0) return
    val codes = remember(text) { ProposalLogic.invisibleCodes(text).joinToString(", ") }
    val message = if (count == 1) {
        stringResource(R.string.proposals_warn_invisible_one, codes)
    } else {
        stringResource(R.string.proposals_warn_invisible_many, count, codes)
    }
    ProposalWarningBanner(
        text = message,
        modifier = modifier,
        actionLabel = if (onRemoveInvisible != null) {
            stringResource(R.string.proposals_remove_invisible)
        } else {
            null
        },
        onAction = onRemoveInvisible,
    )
}

/** The other norms of the group, whole, to see whether one already says the same. */
@Composable
internal fun OtherNorms(item: ProposalItem) {
    val others = item.norms.filter { it.id != item.norm }
    if (others.isEmpty()) return
    val colors = KoineTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp), modifier = Modifier.testTag("proposal_other_norms")) {
        Text(
            text = stringResource(R.string.proposals_other_norms),
            style = MaterialTheme.typography.labelSmall,
            color = colors.mutedForeground,
        )
        others.forEach {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(text = "•", style = MaterialTheme.typography.bodySmall, color = colors.mutedForeground)
                ProposalPlainText(text = it.text, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}
