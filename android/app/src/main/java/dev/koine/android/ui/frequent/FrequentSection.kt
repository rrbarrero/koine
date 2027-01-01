package dev.koine.android.ui.frequent

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.launch.FrequentSpot
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.components.resolveClientIconKind
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlinx.coroutines.delay

data class FrequentActions(
    val state: FrequentState = FrequentState(),
    val onTap: (FrequentSpot) -> Unit = {},
    val onFirstMessage: (FrequentSpot) -> Unit = {},
    val onPin: (FrequentSpot, Boolean) -> Unit = { _, _ -> },
    val onRemove: (FrequentSpot) -> Unit = {},
    val onClose: (String) -> Unit = {},
    val onDismissNotice: () -> Unit = {},
)

val LocalFrequentActions = staticCompositionLocalOf { FrequentActions() }

/** Nothing at all with a koined that has none, or with every one taken off. */
@Composable
fun FrequentSection(hostLabels: Map<String, String>, nowMs: Long, modifier: Modifier = Modifier) {
    val actions = LocalFrequentActions.current
    val sessions = actions.state.sessions ?: return
    if (sessions.spots.isEmpty() && !sessions.counting) return
    val colors = KoineTheme.colors
    var all by rememberSaveable { mutableStateOf(false) }
    val shown = if (all) sessions.spots else sessions.spots.take(FrequentLogic.ROOM)
    val more = sessions.spots.size - shown.size

    Column(modifier.fillMaxWidth().testTag("frequent"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = stringResource(R.string.frequent_title),
            style = MaterialTheme.typography.titleSmall,
            color = colors.mutedForeground,
            modifier = Modifier.padding(start = 4.dp).semantics { heading() },
        )
        Surface(shape = RoundedCornerShape(16.dp), color = colors.card, border = BorderStroke(1.dp, colors.border)) {
            Column {
                shown.forEachIndexed { i, spot ->
                    if (i > 0) HorizontalDivider(color = colors.border)
                    SpotRow(spot, hostLabels, nowMs)
                }
                if (more > 0) {
                    HorizontalDivider(color = colors.border)
                    TextButton(
                        onClick = { all = true },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("frequent_more"),
                    ) { Text(pluralStringResource(R.plurals.frequent_more, more, more)) }
                }
                if (sessions.spots.isEmpty()) {
                    Text(
                        text = stringResource(R.string.frequent_counting),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.mutedForeground,
                        modifier = Modifier.padding(16.dp),
                    )
                }
            }
        }
        val since = sessions.since?.let(::day)
        if (since != null && sessions.spots.isNotEmpty()) {
            Text(
                text = stringResource(R.string.frequent_since, since),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
                modifier = Modifier.padding(start = 4.dp),
            )
        }
    }
}

@Composable
private fun SpotRow(spot: FrequentSpot, hostLabels: Map<String, String>, nowMs: Long) {
    val actions = LocalFrequentActions.current
    val colors = KoineTheme.colors
    val folder = FrequentLogic.projectName(spot.project)
    val client = resolveClientIconKind(spot.client)?.displayName ?: spot.client
    val machine = FrequentLogic.machine(spot, hostLabels)
    val name = spot.name.ifBlank { folder }
    var menu by remember { mutableStateOf(false) }
    val how = when {
        !spot.online -> stringResource(R.string.frequent_state_offline)
        spot.session != null -> openFor(FrequentLogic.openMinutes(spot.session.startedAt, nowMs))
        spot.key in actions.state.opening -> stringResource(R.string.frequent_state_opening)
        else -> null
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Row(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 56.dp)
                .clickable(enabled = spot.key !in actions.state.busy, role = Role.Button) { actions.onTap(spot) }
                .testTag("frequent_${spot.key}")
                .padding(start = 14.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            ClientIcon(kind = spot.client)
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = name,
                        style = MaterialTheme.typography.titleMedium,
                        color = if (spot.online) MaterialTheme.colorScheme.onSurface else colors.mutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (spot.pinned) {
                        Icon(
                            Icons.Outlined.PushPin,
                            contentDescription = stringResource(R.string.frequent_pinned),
                            tint = colors.mutedForeground,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
                // The machine goes last: it is what gets cut.
                Text(
                    text = "$folder · $client · $machine",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (how != null) {
                Text(
                    text = how,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (spot.session != null && spot.online) colors.brandInk else colors.mutedForeground,
                )
            }
        }
        Box {
            IconButton(onClick = { menu = true }, modifier = Modifier.testTag("frequent_menu_${spot.key}")) {
                Icon(
                    Icons.Outlined.MoreVert,
                    contentDescription = stringResource(R.string.frequent_menu, name),
                    tint = colors.mutedForeground,
                )
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, modifier = Modifier.widthIn(max = 300.dp)) {
                Text(
                    text = "${spot.project}\n$client · $machine",
                    style = KoineCodeSmallStyle,
                    color = colors.mutedForeground,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                )
                if (spot.online) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.frequent_first_message)) },
                        onClick = { menu = false; actions.onFirstMessage(spot) },
                    )
                }
                DropdownMenuItem(
                    text = { Text(stringResource(if (spot.pinned) R.string.frequent_unpin else R.string.frequent_pin)) },
                    onClick = { menu = false; actions.onPin(spot, !spot.pinned) },
                )
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.frequent_remove)) },
                    onClick = { menu = false; actions.onRemove(spot) },
                )
            }
        }
    }
}

/** What a tap did, with the way back from it. */
@Composable
fun FrequentNoticeBar(modifier: Modifier = Modifier) {
    val actions = LocalFrequentActions.current
    val notice = actions.state.notice ?: return
    val colors = KoineTheme.colors
    val accessibility = LocalAccessibilityManager.current
    LaunchedEffect(notice) {
        if (!notice.isError && !notice.lasting) {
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
            .testTag("frequent_notice")
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Row(modifier = Modifier.padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = notice.text,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f).padding(vertical = 10.dp),
            )
            if (notice.closes != null) {
                TextButton(
                    onClick = { actions.onClose(notice.closes) },
                    modifier = Modifier.testTag("frequent_close"),
                    colors = ButtonDefaults.textButtonColors(contentColor = LocalContentColor.current),
                ) { Text(stringResource(R.string.frequent_close_it)) }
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

@Composable
private fun openFor(minutes: Long?): String = when {
    minutes == null -> stringResource(R.string.frequent_state_open)
    minutes < 60 -> stringResource(R.string.frequent_state_open_min, minutes.coerceAtLeast(1).toInt())
    minutes < 48 * 60 -> stringResource(R.string.frequent_state_open_hours, (minutes / 60).toInt())
    else -> stringResource(R.string.frequent_state_open_days, (minutes / (24 * 60)).toInt())
}

private fun day(iso: String): String? = runCatching {
    Instant.parse(iso).atZone(ZoneId.systemDefault()).format(DateTimeFormatter.ofPattern("d MMM", Locale.getDefault()))
}.getOrNull()

private const val NOTICE_MS = 12_000L
