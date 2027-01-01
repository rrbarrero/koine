package dev.koine.android.ui.groups

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.groups.GroupOpenLogic
import dev.koine.android.data.groups.MemberOpening
import dev.koine.android.data.groups.OfflineMember
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.ui.components.resolveClientIconKind
import dev.koine.android.ui.theme.KoineTheme

data class GroupOpenActions(
    val onBack: () -> Unit = {},
    val onRefresh: () -> Unit = {},
    val onChoose: (agent: String, on: Boolean) -> Unit = { _, _ -> },
    val onWrite: (String) -> Unit = {},
    val onSend: () -> Unit = {},
)

/** The members of a group that are not connected, to open their sessions at once. */
@Composable
fun GroupOpenScreen(
    state: GroupOpenState,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    actions: GroupOpenActions,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val asked = state.asked.isNotEmpty()
    Column(modifier.fillMaxSize().background(colors.canvas).navigationBarsPadding().imePadding()) {
        // The button is up here so that no keyboard, long list or large text hides it.
        Column(Modifier.fillMaxWidth().background(colors.card).statusBarsPadding()) {
            Row(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = actions.onBack) {
                    Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                }
                Text(
                    state.groupName,
                    style = MaterialTheme.typography.titleLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f).padding(end = 8.dp),
                )
                if (asked) {
                    TextButton(onClick = actions.onBack, modifier = Modifier.testTag("group_open_done")) {
                        Text(stringResource(R.string.group_open_done), maxLines = 1)
                    }
                } else if (state.offline.orEmpty().any { it.ready }) {
                    val n = state.chosen.size
                    Button(
                        onClick = actions.onSend,
                        enabled = n > 0 && !state.sending,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                        modifier = Modifier.testTag("group_open_send"),
                    ) {
                        Text(if (n == 0) stringResource(R.string.group_open_send_none) else stringResource(R.string.group_open_send, n), maxLines = 1)
                    }
                }
            }
            if (state.loading || state.sending) LinearProgressIndicator(Modifier.fillMaxWidth()) else HorizontalDivider(color = colors.border)
        }
        Column(
            Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(16.dp).testTag("group_open_list"),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (state.error != null) {
                Note(state.error, colors.danger)
                if (state.offline == null) TextButton(onClick = actions.onRefresh) { Text(stringResource(R.string.action_retry)) }
            }
            val offline = state.offline ?: return@Column
            if (asked) {
                for (member in offline.filter { it.agent in state.asked }) {
                    MemberRow(member) {
                        when (val how = GroupOpenLogic.opening(cards[member.agent]?.online == true, state.refused[member.agent], state.late)) {
                            MemberOpening.Opening -> Note(stringResource(R.string.group_open_opening))
                            MemberOpening.Online -> Note(stringResource(R.string.group_open_online), colors.online)
                            MemberOpening.NoAnswer -> Note(stringResource(R.string.group_open_no_answer), colors.amberInk)
                            is MemberOpening.Refused -> Note(stringResource(R.string.group_open_refused, how.why), colors.danger)
                        }
                    }
                }
                return@Column
            }
            val (ready, rest) = offline.partition { it.ready }
            when {
                offline.isEmpty() -> Note(stringResource(R.string.group_open_all_online))
                ready.isEmpty() -> Note(stringResource(R.string.group_open_none))
                else -> {
                    val asleep = ready.any { it.asleep }
                    val anew = ready.any { !it.asleep }
                    Note(
                        listOfNotNull(
                            if (anew) stringResource(R.string.group_open_note) else null,
                            if (asleep) stringResource(if (anew) R.string.group_open_note_asleep_too else R.string.group_open_note_asleep) else null,
                        ).joinToString(" "),
                    )
                    OutlinedTextField(
                        value = state.firstMessage,
                        onValueChange = actions.onWrite,
                        enabled = !state.sending,
                        label = { Text(stringResource(R.string.group_open_first)) },
                        placeholder = { Text(stringResource(if (anew) R.string.group_open_first_hint else R.string.group_open_first_hint_asleep)) },
                        maxLines = 4,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier.fillMaxWidth().testTag("group_open_first"),
                    )
                }
            }
            for (member in ready) {
                val on = member.agent in state.chosen
                MemberRow(
                    member,
                    Modifier
                        .toggleable(on, enabled = !state.sending, role = Role.Checkbox) { actions.onChoose(member.agent, it) }
                        .testTag("group_open_${member.agent}"),
                    lead = { Checkbox(checked = on, onCheckedChange = null, enabled = !state.sending) },
                ) { Note(way(member, hostLabels)) }
            }
            if (rest.isNotEmpty() && ready.isNotEmpty()) {
                HorizontalDivider(color = colors.border)
                Text(stringResource(R.string.group_open_rest), style = MaterialTheme.typography.titleSmall)
            }
            for (member in rest) MemberRow(member) { Note(way(member, hostLabels)) }
        }
    }
}

@Composable
private fun MemberRow(
    member: OfflineMember,
    modifier: Modifier = Modifier,
    lead: (@Composable () -> Unit)? = null,
    detail: @Composable () -> Unit,
) {
    Row(
        modifier.fillMaxWidth().heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        lead?.invoke()
        Column(Modifier.weight(1f)) {
            Text(member.shownName, style = MaterialTheme.typography.titleSmall)
            detail()
        }
    }
}

@Composable
private fun Note(text: String, color: Color = KoineTheme.colors.mutedForeground) =
    Text(text, style = MaterialTheme.typography.bodyMedium, color = color)

/** Where it opens, or why it cannot from here. */
@Composable
private fun way(member: OfflineMember, hostLabels: Map<String, String>): String {
    val host = member.host?.let { hostLabels[it]?.trim()?.ifEmpty { null } ?: it }.orEmpty()
    val client = member.client?.let { resolveClientIconKind(it)?.displayName ?: it }.orEmpty()
    val project = member.project.orEmpty()
    val where = listOf(client, FrequentLogic.projectName(project), host).filter { it.isNotBlank() }.joinToString(" · ")
    return when (member.state) {
        "ready" -> where
        "asleep" -> stringResource(R.string.group_open_asleep, where)
        "opening" -> stringResource(R.string.group_open_just_opened)
        "still_open" -> stringResource(if (member.client == "opencode") R.string.group_open_asleep_by_hand else R.string.group_open_still_open, host)
        "no_launcher" -> stringResource(R.string.group_open_no_launcher, host)
        "not_connected" -> stringResource(R.string.group_open_not_connected, host)
        "no_client" -> stringResource(R.string.group_open_no_client, host, client)
        "no_project" -> stringResource(R.string.group_open_no_project, host, project)
        "unknown" -> stringResource(R.string.group_open_unknown)
        "disabled" -> stringResource(R.string.group_open_disabled)
        else -> stringResource(R.string.group_open_other)
    }
}
