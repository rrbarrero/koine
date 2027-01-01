package dev.koine.android.ui.files

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.files.BusFile
import dev.koine.android.data.files.FilesLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.chats.formatFileSize
import dev.koine.android.ui.record.nameOf
import dev.koine.android.ui.theme.KoineTheme

/** From a message's menu: delete the files it carries. Null where it is not offered. */
val LocalDeleteFiles = staticCompositionLocalOf<((List<MessageAttachment>) -> Unit)?> { null }

data class FilesActions(
    val onBack: () -> Unit = {},
    val onRefresh: () -> Unit = {},
    val onAgent: (String?) -> Unit = {},
    val onAsk: (List<BusFile>) -> Unit = {},
)

@Composable
private fun endName(identity: String, cards: Map<String, AgentCard>): String =
    if (FilesLogic.isOperator(identity)) stringResource(R.string.files_you) else nameOf(identity, cards)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun FilesScreen(state: FilesState, cards: Map<String, AgentCard>, actions: FilesActions, modifier: Modifier = Modifier) {
    val colors = KoineTheme.colors
    val files = state.files
    val shown = remember(files, state.agent) { FilesLogic.shown(files.orEmpty(), state.agent) }
    Scaffold(
        modifier = modifier.fillMaxSize(),
        containerColor = colors.canvas,
        topBar = {
            Column(Modifier.fillMaxWidth().background(colors.card).statusBarsPadding()) {
                Row(Modifier.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = actions.onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                    Text(stringResource(R.string.files_title), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                    IconButton(onClick = actions.onRefresh) {
                        Icon(Icons.Outlined.Refresh, stringResource(R.string.files_refresh), tint = colors.mutedForeground)
                    }
                }
                if (state.loading || state.deleting) LinearProgressIndicator(Modifier.fillMaxWidth()) else HorizontalDivider(color = colors.border)
            }
        },
    ) { inner ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().padding(inner).testTag("files_list"),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (files != null && (files.isNotEmpty() || state.agent != null)) {
                item(key = "filters") {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
                        AgentFilter(files, state.agent, cards, actions.onAgent)
                        if (shown.size > 1) {
                            OutlinedButton(
                                onClick = { actions.onAsk(shown) },
                                enabled = !state.deleting,
                                modifier = Modifier.testTag("files_delete_all"),
                            ) {
                                Text(stringResource(if (state.agent == null) R.string.files_delete_all else R.string.files_delete_these, shown.size))
                            }
                        }
                    }
                }
            }
            if (state.error != null) item(key = "error") { Note(state.error, colors.danger) }
            if (state.unsupported) {
                item(key = "empty") { Note(stringResource(R.string.files_unsupported)) }
            } else if (files != null && shown.isEmpty()) {
                item(key = "empty") {
                    Note(state.agent?.let { stringResource(R.string.files_none_of, endName(it, cards)) } ?: stringResource(R.string.files_none))
                }
            }
            items(shown, key = { it.key }) { FileRow(it, cards, enabled = !state.deleting) { actions.onAsk(listOf(it)) } }
        }
    }
}

@Composable
private fun Note(text: String, color: androidx.compose.ui.graphics.Color = KoineTheme.colors.mutedForeground) =
    Text(text, style = MaterialTheme.typography.bodyMedium, color = color)

@Composable
private fun AgentFilter(files: List<BusFile>, chosen: String?, cards: Map<String, AgentCard>, onAgent: (String?) -> Unit) {
    var choosing by remember { mutableStateOf(false) }
    Box {
        FilterChip(
            selected = chosen != null,
            onClick = { choosing = true },
            label = { Text(chosen?.let { endName(it, cards) } ?: stringResource(R.string.record_all_agents)) },
            modifier = Modifier.testTag("files_agent"),
        )
        DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
            val agents = FilesLogic.agents(files, chosen).map { it to endName(it, cards) }.sortedBy { it.second.lowercase() }
            for ((agent, name) in listOf<Pair<String?, String>>(null to stringResource(R.string.record_all_agents)) + agents) {
                DropdownMenuItem(
                    text = { Text(name) },
                    onClick = {
                        choosing = false
                        onAgent(agent)
                    },
                )
            }
        }
    }
}

@Composable
private fun FileRow(file: BusFile, cards: Map<String, AgentCard>, enabled: Boolean, onDelete: () -> Unit) {
    val colors = KoineTheme.colors
    val from = endName(file.sender, cards)
    val to = file.group?.let { stringResource(R.string.files_to_group, it) }
        ?: file.recipient?.let { endName(it, cards) }
        ?: stringResource(R.string.files_to_everyone)
    Surface(shape = RoundedCornerShape(16.dp), color = colors.card, border = BorderStroke(1.dp, colors.border), modifier = Modifier.fillMaxWidth()) {
        Row(Modifier.padding(start = 14.dp, top = 10.dp, bottom = 10.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(file.name, style = MaterialTheme.typography.titleSmall)
                for (line in listOfNotNull(
                    stringResource(R.string.files_who, from, to, formatFileSize(file.size)),
                    stringResource(R.string.files_when, WaitingLogic.formatSince(file.sentAt), FilesLogic.day(file.expiresAt)),
                )) Text(line, style = MaterialTheme.typography.bodySmall, color = colors.mutedForeground)
                if (file.inTask) Text(stringResource(R.string.files_in_task), style = MaterialTheme.typography.bodySmall, color = colors.amberInk)
            }
            IconButton(onClick = onDelete, enabled = enabled, modifier = Modifier.testTag("file_delete_${file.key}")) {
                Icon(Icons.Outlined.Delete, stringResource(R.string.files_delete_cd, file.name, from), tint = colors.mutedForeground)
            }
        }
    }
}

/** Over any screen: the list and a message's menu both ask through it. */
@Composable
fun DeleteFilesDialog(files: List<BusFile>, onDelete: () -> Unit, onCancel: () -> Unit) {
    if (files.isEmpty()) return
    val colors = KoineTheme.colors
    val inTask = files.count { it.inTask }
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(pluralStringResource(R.plurals.files_ask, files.size, files.size)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Column {
                    for (file in files.take(5)) Text("• ${file.name}", color = MaterialTheme.colorScheme.onSurface)
                    if (files.size > 5) Text(pluralStringResource(R.plurals.files_ask_more, files.size - 5, files.size - 5))
                }
                Text(stringResource(R.string.files_ask_body))
                if (inTask > 0) {
                    Text(pluralStringResource(R.plurals.files_ask_in_task, inTask, inTask), color = colors.amberInk)
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDelete, modifier = Modifier.testTag("files_confirm")) {
                Text(stringResource(R.string.files_delete), color = colors.danger)
            }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel)) } },
    )
}
