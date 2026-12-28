package dev.koine.android.ui.agents

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.PauseCircleOutline
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Speed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.quota.QuotaCadenceKey
import dev.koine.android.data.quota.QuotaLogic
import dev.koine.android.data.quota.QuotaResetKind
import dev.koine.android.data.quota.QuotaStateInfo
import dev.koine.android.data.quota.QuotaTone
import dev.koine.android.data.quota.QuotaWindowView
import dev.koine.android.data.quota.TightestQuotaResult
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun quotaToneBarColor(tone: QuotaTone): Color {
    val colors = KoineTheme.colors
    return when (tone) {
        QuotaTone.Low -> colors.danger
        QuotaTone.Warn -> colors.amber
        QuotaTone.Ok -> colors.online
        QuotaTone.Stale, QuotaTone.Disabled -> colors.mutedForeground.copy(alpha = 0.55f)
    }
}

@Composable
fun quotaToneTextColor(tone: QuotaTone): Color {
    val colors = KoineTheme.colors
    return when (tone) {
        QuotaTone.Low -> colors.dangerInk
        QuotaTone.Warn -> colors.amberInk
        QuotaTone.Ok -> colors.onlineInk
        QuotaTone.Stale, QuotaTone.Disabled -> colors.mutedForeground
    }
}

@Composable
fun formatQuotaAge(ageMs: Long, hasValidMeasuredAt: Boolean): String {
    if (!hasValidMeasuredAt) return stringResource(R.string.quotas_status_stale)
    return if (ageMs < 60_000L) {
        stringResource(R.string.quotas_age_just_now)
    } else {
        stringResource(R.string.quotas_age_ago, QuotaLogic.formatDurationShort(ageMs))
    }
}

@Composable
fun formatQuotaUpdated(ageMs: Long, hasValidMeasuredAt: Boolean): String {
    if (!hasValidMeasuredAt) return stringResource(R.string.quotas_status_stale)
    return if (ageMs < 60_000L) {
        stringResource(R.string.quotas_updated_just_now)
    } else {
        stringResource(R.string.quotas_updated_ago, QuotaLogic.formatDurationShort(ageMs))
    }
}

@Composable
fun formatQuotaPauseText(pause: QuotaPause, nowMs: Long = System.currentTimeMillis()): String {
    val until = pause.until
    return if (!until.isNullOrBlank()) {
        stringResource(R.string.quotas_paused_until, QuotaLogic.formatShortClock(until, nowMs))
    } else {
        stringResource(R.string.quotas_paused_generic)
    }
}

@Composable
fun formatCadenceTitle(cadence: String, fallback: String): String {
    return when (QuotaLogic.cadenceKey(cadence)) {
        QuotaCadenceKey.FiveHour -> stringResource(R.string.quotas_cadence_5h)
        QuotaCadenceKey.SevenDay -> stringResource(R.string.quotas_cadence_7d)
        QuotaCadenceKey.Daily -> stringResource(R.string.quotas_cadence_daily)
        QuotaCadenceKey.Monthly -> stringResource(R.string.quotas_cadence_monthly)
        QuotaCadenceKey.Session -> stringResource(R.string.quotas_cadence_session)
        QuotaCadenceKey.Other -> cadence.ifBlank { fallback }
    }
}

@Composable
fun formatWindowResetLong(view: QuotaWindowView, nowMs: Long = System.currentTimeMillis()): String {
    val base = when (view.resetKind) {
        QuotaResetKind.Disabled -> stringResource(R.string.quotas_reset_disabled)
        QuotaResetKind.Expired -> stringResource(
            R.string.quotas_reset_expired,
            view.resetsAt?.let { QuotaLogic.formatShortClock(it, nowMs) }.orEmpty(),
        )
        QuotaResetKind.Countdown -> stringResource(
            R.string.quotas_reset_in,
            QuotaLogic.formatDurationShort(view.remainingToResetMs ?: 0L),
            view.resetsAt?.let { QuotaLogic.formatShortClock(it, nowMs) }.orEmpty(),
        )
        QuotaResetKind.FullWithReset -> stringResource(
            R.string.quotas_reset_full_at,
            view.resetsAt?.let { QuotaLogic.formatShortClock(it, nowMs) }.orEmpty(),
        )
        QuotaResetKind.FullNoTimer -> stringResource(R.string.quotas_reset_full_none)
    }
    return if (view.otherModel) {
        stringResource(R.string.quotas_other_model_prefix, base)
    } else {
        base
    }
}

@Composable
fun QuotaProgressBar(
    pct: Int,
    tone: QuotaTone,
    label: String,
    height: Dp = 7.dp,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val fillFraction = (pct.coerceIn(0, 100)) / 100f
    val fillColor = quotaToneBarColor(tone)
    val cd = "$label: $pct%"

    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(height)
            .clip(RoundedCornerShape(999.dp))
            .background(colors.border)
            .semantics { contentDescription = cd },
    ) {
        if (fillFraction > 0f) {
            Box(
                modifier = Modifier
                    .fillMaxWidth(fillFraction)
                    .fillMaxHeight()
                    .clip(RoundedCornerShape(999.dp))
                    .background(fillColor),
            )
        }
    }
}

@Composable
fun QuotaStatusPill(
    text: String,
    containerColor: Color,
    contentColor: Color,
    borderColor: Color? = null,
) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = containerColor,
        border = borderColor?.let { BorderStroke(1.dp, it) },
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = contentColor,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
fun QuotaPauseBanner(
    pause: QuotaPause,
    nowMs: Long = System.currentTimeMillis(),
    showDetails: Boolean = false,
) {
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = colors.dangerSoft,
        border = BorderStroke(1.dp, colors.dangerBorder),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.PauseCircleOutline,
                    contentDescription = null,
                    tint = colors.dangerInk,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = formatQuotaPauseText(pause, nowMs),
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.dangerInk,
                )
            }
            if (showDetails && pause.windows.isNotEmpty()) {
                Text(
                    text = stringResource(R.string.quotas_paused_detail, pause.windows.joinToString(", ")),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.dangerInk,
                )
            }
        }
    }
}

@Composable
fun QuotaOverrideBanner(
    overrideUntil: String,
    nowMs: Long = System.currentTimeMillis(),
) {
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = colors.brandSoft,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Speed,
                contentDescription = null,
                tint = colors.brandInk,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = stringResource(
                    R.string.quotas_override_until,
                    QuotaLogic.formatShortClock(overrideUntil, nowMs),
                ),
                style = MaterialTheme.typography.labelSmall,
                color = colors.brandInk,
            )
        }
    }
}

@Composable
fun AgentQuotaCompactStrip(
    state: QuotaStateInfo,
    tightest: TightestQuotaResult,
    nowMs: Long = System.currentTimeMillis(),
) {
    val colors = KoineTheme.colors
    val v = tightest.tightView
    val split = remember(tightest.tightWindow) { QuotaLogic.splitQuotaWindow(tightest.tightWindow) }
    val shortLabel = split.cadence.ifBlank { v.label }
    val attenuated = state.stale || v.resetPassed || v.disabled || v.otherModel
    val extraCount = (state.quota.windows.size - 1).coerceAtLeast(0)

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.cardSubtle,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (attenuated) 0.78f else 1f),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    Text(
                        text = shortLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val statusText = when {
                        state.offline -> stringResource(R.string.quotas_status_offline)
                        v.resetPassed -> stringResource(R.string.quotas_status_reset_passed)
                        state.stale -> stringResource(R.string.quotas_status_stale)
                        v.exhausted -> stringResource(R.string.quotas_status_exhausted)
                        v.tone == QuotaTone.Low -> stringResource(R.string.quotas_status_low)
                        v.tone == QuotaTone.Warn -> stringResource(R.string.quotas_status_warn)
                        else -> null
                    }
                    if (statusText != null) {
                        val (bg, fg) = when {
                            v.resetPassed -> colors.amberSoft to colors.amberInk
                            state.offline || state.stale -> colors.border to colors.mutedForeground
                            v.tone == QuotaTone.Low -> colors.dangerSoft to colors.dangerInk
                            v.tone == QuotaTone.Warn -> colors.amberSoft to colors.amberInk
                            else -> colors.onlineSoft to colors.onlineInk
                        }
                        QuotaStatusPill(text = statusText, containerColor = bg, contentColor = fg)
                    }
                }

                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = if (v.disabled) stringResource(R.string.quotas_off) else "${v.pct}%",
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = quotaToneTextColor(v.tone),
                    )
                    Icon(
                        imageVector = Icons.Outlined.ChevronRight,
                        contentDescription = null,
                        tint = colors.mutedForeground,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            QuotaProgressBar(
                pct = v.pct,
                tone = v.tone,
                label = v.label,
                height = 6.dp,
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                val footLeft = when {
                    v.resetPassed -> formatWindowResetLong(v, nowMs)
                    state.offline || state.stale -> formatQuotaUpdated(state.ageMs, state.hasValidMeasuredAt)
                    v.resetKind == QuotaResetKind.Countdown -> formatWindowResetLong(v, nowMs)
                    else -> formatQuotaUpdated(state.ageMs, state.hasValidMeasuredAt)
                }
                Text(
                    text = footLeft,
                    style = MaterialTheme.typography.labelSmall,
                    color = if (v.resetPassed) colors.amberInk else colors.mutedForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (extraCount > 0) {
                    Text(
                        text = stringResource(R.string.quotas_more_windows, extraCount),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.mutedForeground,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun QuotaDetailSheet(
    displayName: String,
    identity: String,
    machineLabel: String,
    card: AgentCard?,
    overrideUntil: String?,
    onDismiss: () -> Unit,
    nowMs: Long = System.currentTimeMillis(),
) {
    val colors = KoineTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val info = remember(card, nowMs) { QuotaLogic.quotaState(card, nowMs) }
    val pause = remember(card) { QuotaLogic.activeQuotaPause(card) }
    val online = card?.online == true

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.card,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp)
                .testTag("quota_detail_sheet"),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // Header
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(9.dp)
                                .clip(CircleShape)
                                .background(if (online) colors.online else colors.mutedForeground.copy(alpha = 0.5f)),
                        )
                        Text(
                            text = displayName,
                            style = MaterialTheme.typography.titleLarge,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    val statusStr = stringResource(
                        if (online) R.string.agents_status_online else R.string.agents_status_offline,
                    )
                    val meta = listOfNotNull(
                        identity,
                        statusStr,
                        card?.kind?.takeIf { it.isNotBlank() },
                        machineLabel.takeIf { it.isNotBlank() },
                    ).joinToString(" · ")
                    Text(
                        text = meta,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                    )
                }
                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.quotas_close))
                }
            }

            if (info == null) {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = colors.cardSubtle,
                    border = BorderStroke(1.dp, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = stringResource(R.string.quotas_no_data_agent),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.mutedForeground,
                        modifier = Modifier.padding(20.dp),
                    )
                }
                return@Column
            }

            val quota = info.quota

            // Summary tags + measured age
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                if (!quota.plan.isNullOrBlank()) {
                    QuotaStatusPill(
                        text = quota.plan,
                        containerColor = colors.brandSoft,
                        contentColor = colors.brandInk,
                    )
                }
                if (quota.source.isNotBlank()) {
                    QuotaStatusPill(
                        text = quota.source,
                        containerColor = colors.cardSubtle,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                        borderColor = colors.border,
                    )
                }
                if (info.offline) {
                    QuotaStatusPill(
                        text = stringResource(R.string.quotas_status_offline),
                        containerColor = colors.border,
                        contentColor = colors.mutedForeground,
                    )
                } else if (info.stale) {
                    QuotaStatusPill(
                        text = stringResource(R.string.quotas_status_stale),
                        containerColor = colors.amberSoft,
                        contentColor = colors.amberInk,
                    )
                }
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Schedule,
                    contentDescription = null,
                    tint = colors.mutedForeground,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = formatQuotaUpdated(info.ageMs, info.hasValidMeasuredAt),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }

            if (pause != null) {
                QuotaPauseBanner(pause = pause, nowMs = nowMs, showDetails = true)
            }

            if (!overrideUntil.isNullOrBlank()) {
                QuotaOverrideBanner(overrideUntil = overrideUntil, nowMs = nowMs)
            }

            if (info.offline || info.stale) {
                val ageText = formatQuotaAge(info.ageMs, info.hasValidMeasuredAt)
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = if (info.offline) colors.cardSubtle else colors.amberSoft,
                    border = BorderStroke(1.dp, if (info.offline) colors.border else colors.amberBorder),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = stringResource(
                                if (info.offline) R.string.quotas_banner_offline_title else R.string.quotas_banner_stale_title,
                            ),
                            style = MaterialTheme.typography.labelLarge,
                            color = if (info.offline) MaterialTheme.colorScheme.onSurface else colors.amberInk,
                        )
                        Text(
                            text = stringResource(
                                if (info.offline) R.string.quotas_banner_offline_body else R.string.quotas_banner_stale_body,
                                ageText,
                            ),
                            style = MaterialTheme.typography.bodySmall,
                            color = if (info.offline) colors.mutedForeground else colors.amberInk,
                        )
                    }
                }
            }

            val groups = remember(quota.windows) { QuotaLogic.groupQuotaWindows(quota.windows) }
            for (group in groups) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (group.name.isNotBlank()) {
                        Text(
                            text = group.name,
                            style = MaterialTheme.typography.titleSmall,
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.padding(top = 4.dp),
                        )
                    }
                    for (item in group.items) {
                        val v = QuotaLogic.quotaWindowView(item.window, info.stale, nowMs)
                        val title = if (group.name.isNotBlank()) {
                            formatCadenceTitle(item.cadence, v.label)
                        } else {
                            v.label
                        }
                        val muted = info.stale || v.resetPassed || v.disabled || v.otherModel

                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = colors.cardSubtle,
                            border = BorderStroke(1.dp, colors.border),
                            modifier = Modifier
                                .fillMaxWidth()
                                .alpha(if (muted) 0.78f else 1f),
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(12.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = title,
                                        style = MaterialTheme.typography.titleSmall,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        val pill: Pair<String, Pair<Color, Color>>? = when {
                                            v.disabled -> stringResource(R.string.quotas_status_disabled) to (colors.border to colors.mutedForeground)
                                            v.otherModel -> stringResource(R.string.quotas_status_other_model) to (colors.border to colors.mutedForeground)
                                            v.resetPassed -> stringResource(R.string.quotas_status_reset_passed) to (colors.amberSoft to colors.amberInk)
                                            v.exhausted -> stringResource(R.string.quotas_status_exhausted) to (colors.dangerSoft to colors.dangerInk)
                                            v.tone == QuotaTone.Low -> stringResource(R.string.quotas_status_low) to (colors.dangerSoft to colors.dangerInk)
                                            v.tone == QuotaTone.Warn -> stringResource(R.string.quotas_status_warn) to (colors.amberSoft to colors.amberInk)
                                            else -> null
                                        }
                                        if (pill != null) {
                                            QuotaStatusPill(
                                                text = pill.first,
                                                containerColor = pill.second.first,
                                                contentColor = pill.second.second,
                                            )
                                        }
                                        Text(
                                            text = if (v.disabled) stringResource(R.string.quotas_off) else "${v.pct}%",
                                            style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.Bold),
                                            color = quotaToneTextColor(v.tone),
                                        )
                                    }
                                }

                                QuotaProgressBar(
                                    pct = v.pct,
                                    tone = v.tone,
                                    label = v.label,
                                    height = 9.dp,
                                )

                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = formatWindowResetLong(v, nowMs),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = if (v.resetPassed) colors.amberInk else colors.mutedForeground,
                                        modifier = Modifier.weight(1f),
                                    )
                                    if (v.id.isNotBlank() && v.id != title) {
                                        Spacer(Modifier.size(8.dp))
                                        Text(
                                            text = v.id,
                                            style = KoineCodeSmallStyle,
                                            color = colors.mutedForeground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
