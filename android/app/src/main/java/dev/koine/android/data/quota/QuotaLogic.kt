package dev.koine.android.data.quota

import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentQuota
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.model.QuotaWindow
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.roundToInt

enum class QuotaTone {
    Ok,
    Warn,
    Low,
    Stale,
    Disabled,
}

enum class QuotaResetKind {
    Disabled,
    Expired,
    Countdown,
    FullWithReset,
    FullNoTimer,
}

enum class QuotaCadenceKey {
    FiveHour,
    SevenDay,
    Daily,
    Monthly,
    Session,
    Other,
}

data class QuotaStateInfo(
    val quota: AgentQuota,
    val ageMs: Long,
    val hasValidMeasuredAt: Boolean,
    val offline: Boolean,
    val stale: Boolean,
    val veryOld: Boolean,
)

data class QuotaWindowView(
    val id: String,
    val label: String,
    val pct: Int,
    val tone: QuotaTone,
    val disabled: Boolean,
    val exhausted: Boolean,
    val resetPassed: Boolean,
    val otherModel: Boolean,
    val resetKind: QuotaResetKind,
    val remainingToResetMs: Long?,
    val resetsAt: String?,
)

data class SplitQuotaWindow(
    val family: String,
    val cadence: String,
)

data class QuotaWindowGroupItem(
    val window: QuotaWindow,
    val cadence: String,
)

data class QuotaWindowGroup(
    val name: String,
    val items: List<QuotaWindowGroupItem>,
)

data class TightestQuotaResult(
    val views: List<Pair<QuotaWindow, QuotaWindowView>>,
    val tightWindow: QuotaWindow,
    val tightView: QuotaWindowView,
)

data class QuotaOverviewEntry(
    val identity: String,
    val displayName: String,
    val kind: String,
    val machineLabel: String,
    val online: Boolean,
    val state: QuotaStateInfo,
    val tightest: TightestQuotaResult,
    val pause: QuotaPause?,
    val overrideUntil: String?,
)

object QuotaLogic {
    const val QUOTA_STALE_MS: Long = 15L * 60L * 1000L
    const val QUOTA_COLLAPSE_OFFLINE_MS: Long = 24L * 60L * 60L * 1000L

    private val LABEL_SPLIT_REGEX =
        Regex("^(.+?)\\s+(\\d+\\s*[hdwmy]|daily|weekly|monthly|session)$", RegexOption.IGNORE_CASE)
    private val ID_SPLIT_REGEX =
        Regex("^([a-z0-9_]+)[-_](5h|7d|daily|weekly|monthly|session)$", RegexOption.IGNORE_CASE)

    fun quotaState(card: AgentCard?, nowMs: Long = System.currentTimeMillis()): QuotaStateInfo? {
        val quota = card?.quota ?: return null
        if (quota.windows.isEmpty()) return null
        val measuredMs = parseIsoMillis(quota.measuredAt)
        val hasValidMeasuredAt = measuredMs != null
        val ageMs = if (measuredMs != null) (nowMs - measuredMs).coerceAtLeast(0L) else Long.MAX_VALUE
        val offline = !card.online
        val stale = offline || !hasValidMeasuredAt || ageMs >= QUOTA_STALE_MS
        val veryOld = offline && (!hasValidMeasuredAt || ageMs >= QUOTA_COLLAPSE_OFFLINE_MS)
        return QuotaStateInfo(
            quota = quota,
            ageMs = ageMs,
            hasValidMeasuredAt = hasValidMeasuredAt,
            offline = offline,
            stale = stale,
            veryOld = veryOld,
        )
    }

    fun quotaWindowView(
        w: QuotaWindow,
        stale: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ): QuotaWindowView {
        val remaining = if (w.remaining.isFinite()) {
            w.remaining.coerceIn(0.0, 1.0)
        } else {
            0.0
        }
        val pct = (remaining * 100.0).roundToInt()
        val label = w.label?.takeIf { it.isNotBlank() } ?: w.id
        val resetMs = w.resetsAt?.let(::parseIsoMillis)
        val hasReset = resetMs != null && resetMs > 0L
        val disabled = w.disabled
        val resetPassed = !disabled && remaining < 1.0 && hasReset && resetMs!! <= nowMs
        val exhausted = !disabled && pct == 0
        val otherModel = !disabled && w.otherModel

        val tone = when {
            disabled -> QuotaTone.Disabled
            stale || resetPassed || otherModel -> QuotaTone.Stale
            pct < 20 -> QuotaTone.Low
            pct <= 50 -> QuotaTone.Warn
            else -> QuotaTone.Ok
        }

        val (resetKind, remainingToResetMs) = when {
            disabled -> QuotaResetKind.Disabled to null
            resetPassed -> QuotaResetKind.Expired to null
            hasReset && remaining < 1.0 -> QuotaResetKind.Countdown to (resetMs!! - nowMs).coerceAtLeast(0L)
            hasReset -> QuotaResetKind.FullWithReset to null
            else -> QuotaResetKind.FullNoTimer to null
        }

        return QuotaWindowView(
            id = w.id,
            label = label,
            pct = pct,
            tone = tone,
            disabled = disabled,
            exhausted = exhausted,
            resetPassed = resetPassed,
            otherModel = otherModel,
            resetKind = resetKind,
            remainingToResetMs = remainingToResetMs,
            resetsAt = w.resetsAt,
        )
    }

    fun splitQuotaWindow(w: QuotaWindow): SplitQuotaWindow {
        val label = (w.label?.takeIf { it.isNotBlank() } ?: w.id).trim()
        val labelMatch = LABEL_SPLIT_REGEX.matchEntire(label)
        if (labelMatch != null) {
            return SplitQuotaWindow(
                family = labelMatch.groupValues[1].trim(),
                cadence = labelMatch.groupValues[2].trim(),
            )
        }
        val id = w.id.trim()
        val idMatch = ID_SPLIT_REGEX.matchEntire(id)
        if (idMatch != null) {
            val rawFamily = idMatch.groupValues[1]
            val family = if (rawFamily.equals("3p", ignoreCase = true)) {
                "3P"
            } else {
                rawFamily.replaceFirstChar { it.titlecase(Locale.ROOT) }
            }
            val rawCadence = idMatch.groupValues[2]
            val cadence = if (rawCadence.equals("weekly", ignoreCase = true)) "7d" else rawCadence
            return SplitQuotaWindow(family = family, cadence = cadence)
        }
        return SplitQuotaWindow(family = "", cadence = label)
    }

    fun cadenceKey(cadence: String): QuotaCadenceKey {
        return when (cadence.lowercase(Locale.ROOT).replace(Regex("\\s+"), "")) {
            "5h" -> QuotaCadenceKey.FiveHour
            "7d", "weekly" -> QuotaCadenceKey.SevenDay
            "24h", "1d", "daily" -> QuotaCadenceKey.Daily
            "30d", "monthly" -> QuotaCadenceKey.Monthly
            "session" -> QuotaCadenceKey.Session
            else -> QuotaCadenceKey.Other
        }
    }

    fun groupQuotaWindows(windows: List<QuotaWindow>): List<QuotaWindowGroup> {
        val map = LinkedHashMap<String, MutableList<QuotaWindowGroupItem>>()
        val names = HashMap<String, String>()
        for (w in windows) {
            val split = splitQuotaWindow(w)
            val key = split.family.lowercase(Locale.ROOT)
            if (key !in map) {
                map[key] = mutableListOf()
                names[key] = split.family
            }
            map.getValue(key).add(QuotaWindowGroupItem(window = w, cadence = split.cadence))
        }
        val order = map.entries.map { (k, items) -> QuotaWindowGroup(name = names.getValue(k), items = items) }
        val hasFamilies = order.any { it.name.isNotEmpty() && it.items.size > 1 } ||
            order.count { it.name.isNotEmpty() } > 1
        if (!hasFamilies) {
            return listOf(
                QuotaWindowGroup(
                    name = "",
                    items = windows.map { QuotaWindowGroupItem(window = it, cadence = "") },
                ),
            )
        }
        return order
    }

    fun tightestQuota(info: QuotaStateInfo, nowMs: Long = System.currentTimeMillis()): TightestQuotaResult {
        val views = info.quota.windows.map { w -> w to quotaWindowView(w, info.stale, nowMs) }
        val live = views.filter { (_, v) -> !v.disabled && !v.otherModel }
        val candidates = live.ifEmpty { views }
        val tight = candidates.reduce { a, b -> if (b.second.pct < a.second.pct) b else a }
        return TightestQuotaResult(
            views = views,
            tightWindow = tight.first,
            tightView = tight.second,
        )
    }

    fun activeQuotaPause(card: AgentCard?): QuotaPause? {
        return if (card?.online == true) card.quotaPause else null
    }

    fun activeQuotaOverrideUntil(
        admin: AdminAgentRecord?,
        nowMs: Long = System.currentTimeMillis(),
    ): String? {
        val until = admin?.quotaOverrideUntil ?: return null
        val untilMs = parseIsoMillis(until) ?: return null
        return if (untilMs > nowMs) until else null
    }

    fun buildQuotaOverviewEntries(
        cards: Map<String, AgentCard>,
        adminAgents: List<AdminAgentRecord>,
        hostLabels: Map<String, String>,
        unassignedLabel: String,
        nowMs: Long = System.currentTimeMillis(),
    ): List<QuotaOverviewEntry> {
        val adminById = adminAgents.associateBy { it.id }
        return cards.values.mapNotNull { card ->
            if (card.kind == "operator" || card.kind == "launcher") return@mapNotNull null
            val info = quotaState(card, nowMs) ?: return@mapNotNull null
            if (info.veryOld) return@mapNotNull null
            val tightest = tightestQuota(info, nowMs)
            val machineLabel = card.host.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }
                ?: unassignedLabel
            QuotaOverviewEntry(
                identity = card.identity,
                displayName = card.displayName,
                kind = card.kind,
                machineLabel = machineLabel,
                online = card.online,
                state = info,
                tightest = tightest,
                pause = activeQuotaPause(card),
                overrideUntil = activeQuotaOverrideUntil(adminById[card.identity], nowMs),
            )
        }.sortedWith(
            compareBy<QuotaOverviewEntry> { it.state.stale || it.tightest.tightView.resetPassed }
                .thenBy { it.tightest.tightView.pct }
                .thenByDescending { it.pause != null }
                .thenBy { it.displayName.lowercase(Locale.ROOT) },
        )
    }

    fun formatDurationShort(ms: Long): String {
        val secs = (ms / 1000L).coerceAtLeast(0L)
        if (secs < 60L) return "<1m"
        val mins = secs / 60L
        if (mins < 60L) return "${mins}m"
        val hours = mins / 60L
        if (hours < 24L) {
            val remM = mins % 60L
            return if (remM > 0L) "${hours}h ${remM}m" else "${hours}h"
        }
        val days = hours / 24L
        val remH = hours % 24L
        return if (remH > 0L) "${days}d ${remH}h" else "${days}d"
    }

    fun formatShortClock(
        iso: String,
        nowMs: Long = System.currentTimeMillis(),
        zone: ZoneId = ZoneId.systemDefault(),
        locale: Locale = Locale.getDefault(),
    ): String {
        val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return iso
        val local = instant.atZone(zone)
        val nowLocal = Instant.ofEpochMilli(nowMs).atZone(zone)
        return if (local.toLocalDate() == nowLocal.toLocalDate()) {
            DateTimeFormatter.ofPattern("HH:mm", locale).format(local)
        } else {
            DateTimeFormatter.ofPattern("d MMM HH:mm", locale).format(local)
        }
    }

    fun parseIsoMillis(iso: String?): Long? {
        if (iso.isNullOrBlank()) return null
        return runCatching { Instant.parse(iso).toEpochMilli() }.getOrNull()
    }
}
