package dev.koine.android.ui.record

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.record.RecordFilter
import dev.koine.android.data.record.RecordLogic
import dev.koine.android.data.record.RecordPeriod
import dev.koine.android.data.record.RecordRow
import dev.koine.android.data.record.RequestTime
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.components.resolveClientIconKind
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme
import kotlinx.coroutines.delay

data class RecordActions(
    val onBack: () -> Unit = {},
    val onRefresh: () -> Unit = {},
    val onFilter: (RecordFilter) -> Unit = {},
    val onClear: () -> Unit = {},
    val onDone: (RecordRow) -> Unit = {},
    val onUndo: (String) -> Unit = {},
    val onDismissNotice: () -> Unit = {},
    val onRemoveReader: (String) -> Unit = {},
    val onPrepareSend: (rows: List<RecordRow>, one: Boolean) -> Unit = { _, _ -> },
    val onSend: (to: String, message: String) -> Unit = { _, _ -> },
    val onCancelSend: () -> Unit = {},
)

/**
 * The requests agents asked to confirm. Nothing here uses rememberSaveable for a command or a
 * search: that would write them to the device.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun RecordScreen(
    state: RecordState,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    actions: RecordActions,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val record = state.record
    val filter = state.filter
    var repeatedFirst by remember { mutableStateOf(false) }
    var unfolded by remember { mutableStateOf(emptySet<String>()) }
    val rows = remember(record, repeatedFirst) { RecordLogic.sorted(record?.rows.orEmpty(), repeatedFirst) }

    Scaffold(
        modifier = modifier.fillMaxSize(),
        containerColor = colors.canvas,
        topBar = {
            Column(Modifier.fillMaxWidth().background(colors.card).statusBarsPadding()) {
                Row(Modifier.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = actions.onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                    Text(stringResource(R.string.record_title), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                    IconButton(onClick = actions.onRefresh) {
                        Icon(Icons.Outlined.Refresh, stringResource(R.string.record_refresh), tint = colors.mutedForeground)
                    }
                }
                if (state.loading) LinearProgressIndicator(Modifier.fillMaxWidth()) else HorizontalDivider(color = colors.border)
            }
        },
        bottomBar = { NoticeBar(state, actions, Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) },
    ) { inner ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().padding(inner).testTag("record_list"),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "filters") {
                Filters(state, cards, repeatedFirst, onOrder = { repeatedFirst = it }, actions)
            }
            if (record != null && rows.isNotEmpty()) {
                item(key = "actions") {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = { actions.onPrepareSend(rows, false) },
                            modifier = Modifier.testTag("record_send"),
                        ) { Text(stringResource(R.string.record_send)) }
                        if (!filter.period.cleared) {
                            OutlinedButton(
                                onClick = actions.onClear,
                                enabled = !state.busy && RecordLogic.hasOver(record),
                                modifier = Modifier.testTag("record_clear"),
                            ) { Text(stringResource(R.string.record_clear)) }
                        }
                    }
                }
            }
            // Above the list: it may hold 2,000 rows.
            if (state.error != null) item(key = "error") { Note(state.error, error = true) }
            items(state.readers, key = { "reader_${it.agent}" }) { reader ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = stringResource(R.string.record_reader, nameOf(reader.agent, cards), WaitingLogic.formatSince(reader.since)),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(onClick = { actions.onRemoveReader(reader.agent) }, enabled = !state.busy) {
                        Text(stringResource(R.string.record_reader_remove))
                    }
                }
            }
            items(rows, key = { it.first.id }) { row ->
                val id = row.first.id
                RowCard(row, cards, hostLabels, open = id in unfolded, busy = state.busy, actions) {
                    unfolded = if (id in unfolded) unfolded - id else unfolded + id
                }
            }
            if (record != null && record.moreRows > 0) {
                item(key = "more") { Note(pluralStringResource(R.plurals.record_more, record.moreRows, record.moreRows)) }
            }
            val empty = when {
                state.unsupported -> R.string.record_unsupported
                record == null -> null
                record.keep == "off" -> R.string.record_off
                rows.isNotEmpty() -> null
                filter.search.isNotBlank() -> R.string.record_none_search
                record.lastClear != null && !filter.period.cleared -> R.string.record_none_cleared
                else -> R.string.record_none
            }
            if (empty != null) item(key = "empty") { Note(stringResource(empty)) }
        }
    }
    state.send?.let { SendDialog(it, cards, actions) }
}

@Composable
private fun Filters(
    state: RecordState,
    cards: Map<String, AgentCard>,
    repeatedFirst: Boolean,
    onOrder: (Boolean) -> Unit,
    actions: RecordActions,
) {
    val filter = state.filter
    val colors = KoineTheme.colors
    var choosing by remember { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        OutlinedTextField(
            value = filter.search,
            onValueChange = { actions.onFilter(filter.copy(search = it)) },
            modifier = Modifier.fillMaxWidth().testTag("record_search"),
            placeholder = { Text(stringResource(R.string.record_search)) },
            leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null, tint = colors.mutedForeground) },
            singleLine = true,
            shape = RoundedCornerShape(14.dp),
        )
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for ((period, label) in PERIODS) {
                FilterChip(
                    selected = filter.period == period,
                    onClick = { actions.onFilter(filter.copy(period = period)) },
                    label = { Text(stringResource(label)) },
                )
            }
        }
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box {
                FilterChip(
                    selected = filter.agent != null,
                    onClick = { choosing = true },
                    label = { Text(filter.agent?.let { nameOf(it, cards) } ?: stringResource(R.string.record_all_agents)) },
                )
                DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                    val agents = (state.record?.rows.orEmpty().map { it.first.agent } + listOfNotNull(filter.agent))
                        .distinct().sortedBy { nameOf(it, cards).lowercase() }
                    for (agent in listOf<String?>(null) + agents) {
                        DropdownMenuItem(
                            text = { Text(agent?.let { nameOf(it, cards) } ?: stringResource(R.string.record_all_agents)) },
                            onClick = {
                                choosing = false
                                actions.onFilter(filter.copy(agent = agent))
                            },
                        )
                    }
                }
            }
            FilterChip(
                selected = repeatedFirst,
                onClick = { onOrder(!repeatedFirst) },
                label = { Text(stringResource(R.string.record_repeated)) },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RowCard(
    row: RecordRow,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    open: Boolean,
    busy: Boolean,
    actions: RecordActions,
    onToggle: () -> Unit,
) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    val c = row.first
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(1.dp, if (row.waiting) colors.amberBorder else colors.border),
        modifier = Modifier.fillMaxWidth().testTag("record_${c.id}"),
    ) {
        Column {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(
                        role = Role.Button,
                        onClickLabel = stringResource(if (open) R.string.record_fold else R.string.record_unfold),
                        onClick = onToggle,
                    )
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = nameOf(c.agent, cards),
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Text(WaitingLogic.formatSince(c.at), style = MaterialTheme.typography.bodySmall, color = colors.mutedForeground)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = if (open) c.command.ifBlank { c.tool } else RecordLogic.oneLine(c),
                        style = KoineCodeSmallStyle,
                        maxLines = if (open) Int.MAX_VALUE else 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (row.times.size > 1) Text("×${row.times.size}", style = MaterialTheme.typography.labelLarge, color = colors.brandInk)
                }
                val said = buildList {
                    add(ending(c.outcome, row.times.firstOrNull()))
                    if (row.cleared) add(stringResource(R.string.record_is_cleared))
                    row.againSinceCleared?.let { add(stringResource(R.string.record_again)) }
                }
                Text(
                    text = said.joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (row.waiting) colors.amberInk else colors.mutedForeground,
                )
            }
            if (open) Details(row, cards, hostLabels)
            FlowRow(modifier = Modifier.padding(horizontal = 4.dp)) {
                if (open) {
                    TextButton(onClick = { copy(context, c.command.ifBlank { c.tool }) }) { Text(stringResource(R.string.record_copy)) }
                }
                if (!row.waiting) {
                    if (open) {
                        TextButton(onClick = { actions.onPrepareSend(listOf(row), true) }) { Text(stringResource(R.string.record_fix)) }
                    }
                    if (!row.cleared) {
                        TextButton(
                            onClick = { actions.onDone(row) },
                            enabled = !busy,
                            modifier = Modifier.testTag("record_done_${c.id}"),
                        ) { Text(stringResource(R.string.record_done_button)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun Details(row: RecordRow, cards: Map<String, AgentCard>, hostLabels: Map<String, String>) {
    val c = row.first
    val machine = hostLabels[c.host]?.ifBlank { null } ?: c.host
    val client = resolveClientIconKind(c.client)?.displayName ?: c.client
    Column(Modifier.padding(horizontal = 14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (c.cut) Note(stringResource(R.string.record_cut))
        if (c.command.contains(HIDDEN)) Note(stringResource(R.string.record_hidden, HIDDEN))
        Note(listOf(c.cwd, client, machine).filter { it.isNotBlank() }.joinToString(" · "))
        WHY[c.why]?.let { Note(stringResource(it)) }
        row.asked?.let { Note(stringResource(R.string.record_asked, nameOf(it.to, cards), WaitingLogic.formatSince(it.at))) }
        for (t in row.times.take(MAX_TIMES)) {
            val reason = t.reason?.let { ": “$it”" }.orEmpty()
            Note("${WaitingLogic.formatSince(t.at)} · ${ending(t.outcome, t)}$reason")
        }
        val older = row.times.size - MAX_TIMES
        if (older > 0) Note(pluralStringResource(R.plurals.record_older, older, older))
    }
}

@Composable
private fun SendDialog(send: RecordSend, cards: Map<String, AgentCard>, actions: RecordActions) {
    val colors = KoineTheme.colors
    val agents = remember(send.rows, cards) { RecordLogic.candidates(send.rows, cards) { nameOf(it, cards) } }
    var to by remember { mutableStateOf(agents.firstOrNull { cards[it]?.online == true }) }
    var message by remember { mutableStateOf(send.message) }
    AlertDialog(
        onDismissRequest = actions.onCancelSend,
        title = { Text(stringResource(if (send.one) R.string.record_fix_title else R.string.record_send_title)) },
        text = {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                item {
                    val n = send.rows.size
                    Text(
                        if (send.one) stringResource(R.string.record_fix_body)
                        else pluralStringResource(R.plurals.record_send_body, n, n),
                    )
                }
                items(agents, key = { it }) { agent ->
                    // koined refuses a message to an agent that is not connected.
                    val online = cards[agent]?.online == true
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                            .selectable(selected = agent == to, enabled = online && !send.sending, role = Role.RadioButton) { to = agent }
                            .testTag("record_to_$agent"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        RadioButton(selected = agent == to, onClick = null, enabled = online)
                        Column {
                            Text(
                                nameOf(agent, cards),
                                style = MaterialTheme.typography.bodyLarge,
                                color = if (online) MaterialTheme.colorScheme.onSurface else colors.mutedForeground,
                            )
                            if (!online) {
                                Text(
                                    stringResource(R.string.record_agent_offline),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.mutedForeground,
                                )
                            }
                        }
                    }
                }
                item {
                    OutlinedTextField(
                        value = message,
                        onValueChange = { message = it },
                        enabled = !send.sending,
                        label = { Text(stringResource(R.string.record_message)) },
                        maxLines = 6,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (send.error != null) item { Note(stringResource(R.string.record_not_sent, send.error), error = true) }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { to?.let { actions.onSend(it, message) } },
                enabled = to != null && message.isNotBlank() && !send.sending,
                modifier = Modifier.testTag("record_send_confirm"),
            ) { Text(stringResource(if (send.sending) R.string.record_sending else R.string.record_send_confirm)) }
        },
        dismissButton = {
            TextButton(onClick = actions.onCancelSend, enabled = !send.sending) { Text(stringResource(R.string.action_cancel)) }
        },
    )
}

@Composable
private fun NoticeBar(state: RecordState, actions: RecordActions, modifier: Modifier) {
    val notice = state.notice ?: return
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
        modifier = modifier.fillMaxWidth().testTag("record_notice").semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Row(Modifier.padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(notice.text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f).padding(vertical = 10.dp))
            if (notice.undo != null) {
                TextButton(
                    onClick = { actions.onUndo(notice.undo) },
                    enabled = !state.busy,
                    modifier = Modifier.testTag("record_undo"),
                    colors = ButtonDefaults.textButtonColors(contentColor = LocalContentColor.current),
                ) { Text(stringResource(R.string.norms_undo)) }
            }
            IconButton(onClick = actions.onDismissNotice) {
                Icon(Icons.Outlined.Close, stringResource(R.string.quotas_close), Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun Note(text: String, error: Boolean = false) = Text(
    text = text,
    style = MaterialTheme.typography.bodySmall,
    color = if (error) KoineTheme.colors.danger else KoineTheme.colors.mutedForeground,
)

@Composable
private fun ending(outcome: String, time: RequestTime?): String = stringResource(
    when (outcome) {
        "approved" -> R.string.record_approved
        "denied" -> R.string.record_denied
        "expired" -> if (time?.notRun == true) R.string.record_not_run else R.string.record_expired
        "waiting" -> R.string.record_waiting
        "in_client" -> R.string.record_in_client
        else -> R.string.record_unknown
    },
)

/** Marked as sensitive, so that the system does not show it in its preview. */
private fun copy(context: Context, text: String) {
    val clip = ClipData.newPlainText("command", text)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    }
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
}

private val PERIODS = listOf(
    RecordPeriod.Today to R.string.record_today,
    RecordPeriod.Week to R.string.record_week,
    RecordPeriod.Month to R.string.record_month,
    RecordPeriod.Cleared to R.string.record_show_cleared,
)
private val WHY = mapOf(
    "no_rule" to R.string.record_why_no_rule,
    "broken_by_form" to R.string.record_why_form,
    "ask_rule" to R.string.record_why_ask_rule,
    "outside_sandbox" to R.string.record_why_sandbox,
    "network" to R.string.record_why_network,
    "client_settings" to R.string.record_why_settings,
)
private const val HIDDEN = "[hidden]"
private const val MAX_TIMES = 20
private const val NOTICE_MS = 12_000L
