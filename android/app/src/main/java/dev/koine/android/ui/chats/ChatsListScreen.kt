package dev.koine.android.ui.chats

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Bookmarks
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.GroupAdd
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.chats.ChatListRow
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.approvals.ApprovalKind
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.ui.approvals.shortAge
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.ui.components.AgentPicture
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.wake.LocalWakeActions
import dev.koine.android.ui.wake.asleepAmong
import dev.koine.android.ui.wake.presenceWord
import dev.koine.android.ui.theme.KoineTheme
import kotlinx.coroutines.delay
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Composable
fun ChatsListScreen(
    agentSummaries: List<AgentConversationSummary>,
    groupSummaries: List<GroupConversationSummary>,
    groups: List<GroupInfo>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    approvals: List<ApprovalItem> = emptyList(),
    favorites: Set<String> = emptySet(),
    favoritesSupported: Boolean = false,
    isLoading: Boolean,
    onRefresh: () -> Unit,
    onOpenChat: (ChatTarget) -> Unit,
    onOpenApprovals: () -> Unit = {},
    onToggleFavorite: (ChatTarget) -> Unit = {},
    onCreateGroup: () -> Unit = {},
    onOpenStarred: () -> Unit = {},
    showOfflineAgents: Boolean = true,
    onOpenSettings: () -> Unit = {},
    nowMsOverride: Long? = null,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    var query by rememberSaveable { mutableStateOf("") }
    var liveNowMs by remember { mutableLongStateOf(nowMsOverride ?: System.currentTimeMillis()) }

    LaunchedEffect(approvals.isNotEmpty(), nowMsOverride) {
        if (nowMsOverride != null) {
            liveNowMs = nowMsOverride
            return@LaunchedEffect
        }
        val intervalMs = if (approvals.isNotEmpty()) 1_000L else 60_000L
        while (true) {
            liveNowMs = System.currentTimeMillis()
            delay(intervalMs)
        }
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, nowMsOverride) {
        if (nowMsOverride != null) {
            onDispose {}
        } else {
            val observer = LifecycleEventObserver { _, event ->
                if (event == Lifecycle.Event.ON_START || event == Lifecycle.Event.ON_RESUME) {
                    liveNowMs = System.currentTimeMillis()
                }
            }
            lifecycleOwner.lifecycle.addObserver(observer)
            onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
        }
    }

    val effectiveFavorites = if (favoritesSupported) favorites else emptySet()
    val asleep = asleepAmong(cards.keys)
    val sections = remember(
        asleep,
        agentSummaries,
        groupSummaries,
        groups,
        cards,
        hostLabels,
        approvals,
        effectiveFavorites,
        query,
        showOfflineAgents,
        liveNowMs,
    ) {
        ChatLogic.buildChatListSections(
            agentSummaries = agentSummaries,
            groupSummaries = groupSummaries,
            groups = groups,
            cards = cards,
            hostLabels = hostLabels,
            approvals = approvals,
            favorites = effectiveFavorites,
            query = query,
            showOfflineAgents = showOfflineAgents,
            asleep = asleep,
            nowMs = liveNowMs,
        )
    }
    val emptyBecauseAllOffline = remember(
        sections.isEmpty,
        showOfflineAgents,
        query,
        agentSummaries,
        groupSummaries,
        groups,
        cards,
        hostLabels,
        approvals,
        effectiveFavorites,
        liveNowMs,
    ) {
        if (!sections.isEmpty || showOfflineAgents || query.isNotBlank()) {
            false
        } else {
            !ChatLogic.buildChatListSections(
                agentSummaries = agentSummaries,
                groupSummaries = groupSummaries,
                groups = groups,
                cards = cards,
                hostLabels = hostLabels,
                approvals = approvals,
                favorites = effectiveFavorites,
                query = "",
                showOfflineAgents = true,
                nowMs = liveNowMs,
            ).isEmpty
        }
    }

    val listState = rememberLazyListState()
    val hasAnyChatsOrGroups = groups.isNotEmpty() || cards.values.any { ChatLogic.isChatCapableAgent(it.kind) }

    // Prevent LazyColumn from jumping to the top ONLY when the user is scrolled down AND
    // the previously first-visible chat itself moved upward; anchor to the next visible chat
    // using non-suspending requestScrollToItem so dragging never freezes saved scroll state.
    val allItemKeys = remember(sections, isLoading) {
        buildList<Any> {
            add("chats_header")
            add("chats_search")
            if (isLoading && sections.isEmpty) {
                repeat(4) { add("chat_skeleton_$it") }
            } else if (sections.isEmpty) {
                add("chats_empty")
            } else {
                if (sections.waiting.isNotEmpty()) {
                    add("section_waiting")
                    sections.waiting.forEach { add("wait_${it.target.key}") }
                }
                if (sections.asking.isNotEmpty()) {
                    add("section_asking")
                    sections.asking.forEach { add(it.target.key) }
                }
                if (sections.favorites.isNotEmpty()) {
                    add("section_favorites")
                    sections.favorites.forEach { add(it.target.key) }
                }
                if (sections.recent.isNotEmpty()) {
                    if (sections.waiting.isNotEmpty() || sections.asking.isNotEmpty() || sections.favorites.isNotEmpty()) {
                        add("section_recent")
                    }
                    sections.recent.forEach { add(it.target.key) }
                }
            }
            add("chats_bottom_spacer")
        }
    }
    val currentAllItemKeys by rememberUpdatedState(allItemKeys)
    var lastStableOrder by remember { mutableStateOf(allItemKeys) }
    var lastVisibleAnchor by remember { mutableStateOf<Pair<Any?, Boolean>>(null to false) }
    LaunchedEffect(listState) {
        snapshotFlow {
            val idx = listState.firstVisibleItemIndex
            val off = listState.firstVisibleItemScrollOffset
            val keys = currentAllItemKeys
            val firstKey = keys.getOrNull(idx)
            firstKey to (idx > 0 || off > 0)
        }.collect { anchor ->
            if (lastStableOrder == currentAllItemKeys) {
                lastVisibleAnchor = anchor
            }
        }
    }
    SideEffect {
        if (allItemKeys != lastStableOrder) {
            val (prevFirstKey, wasScrolledDown) = lastVisibleAnchor
            val targetIdx = if (prevFirstKey != null) {
                computeScrollAnchorAfterReorder(
                    oldOrder = lastStableOrder,
                    newOrder = allItemKeys,
                    prevFirstVisibleKey = prevFirstKey,
                    wasScrolledDown = wasScrolledDown,
                )
            } else {
                null
            }
            if (targetIdx != null) {
                listState.requestScrollToItem(targetIdx, 0)
            }
            lastStableOrder = allItemKeys
            val curIdx = targetIdx ?: listState.firstVisibleItemIndex
            val curOff = if (targetIdx != null) 0 else listState.firstVisibleItemScrollOffset
            lastVisibleAnchor = allItemKeys.getOrNull(curIdx) to (curIdx > 0 || curOff > 0)
        }
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .testTag("chats_lazy_column"),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "chats_header") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.chats_title),
                    style = MaterialTheme.typography.headlineMedium,
                    color = MaterialTheme.colorScheme.onBackground,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    FilledTonalButton(
                        onClick = onCreateGroup,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = colors.brandSoft,
                            contentColor = colors.brandInk,
                        ),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                        modifier = Modifier.testTag("new_group_btn"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.GroupAdd,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = stringResource(R.string.groups_new_button),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                    IconButton(
                        onClick = onOpenStarred,
                        modifier = Modifier.testTag("chats_starred_btn"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Bookmarks,
                            contentDescription = stringResource(R.string.starred_open_cd),
                            tint = colors.mutedForeground,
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
            }
        }

        item(key = "chats_search") {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier.fillMaxWidth(),
                placeholder = { Text(stringResource(R.string.chats_search_placeholder)) },
                singleLine = true,
                shape = RoundedCornerShape(14.dp),
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Outlined.Search,
                        contentDescription = null,
                        tint = colors.mutedForeground,
                    )
                },
                trailingIcon = {
                    if (query.isNotEmpty()) {
                        IconButton(onClick = { query = "" }) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = null,
                                tint = colors.mutedForeground,
                            )
                        }
                    }
                },
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.brand,
                    unfocusedBorderColor = colors.border,
                    focusedContainerColor = colors.card,
                    unfocusedContainerColor = colors.card,
                ),
            )
        }

        if (isLoading && sections.isEmpty) {
            items(4, key = { "chat_skeleton_$it" }) {
                ChatRowSkeleton()
            }
        } else if (sections.isEmpty) {
            item(key = "chats_empty") {
                val searching = query.isNotBlank()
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
                                imageVector = Icons.Outlined.ChatBubbleOutline,
                                contentDescription = null,
                                tint = colors.brandInk,
                                modifier = Modifier.size(26.dp),
                            )
                        }
                        Text(
                            text = stringResource(
                                when {
                                    searching -> R.string.chats_empty_search_title
                                    emptyBecauseAllOffline -> R.string.offline_hidden_empty_title
                                    else -> R.string.chats_empty_title
                                },
                            ),
                            style = MaterialTheme.typography.titleLarge,
                            textAlign = TextAlign.Center,
                        )
                        Text(
                            text = stringResource(
                                when {
                                    searching -> R.string.chats_empty_search_body
                                    emptyBecauseAllOffline -> R.string.offline_hidden_empty_chats_body
                                    hasAnyChatsOrGroups -> R.string.chats_empty_hint_agents
                                    else -> R.string.chats_empty_body
                                },
                            ),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.mutedForeground,
                            textAlign = TextAlign.Center,
                        )
                        if (emptyBecauseAllOffline) {
                            OutlinedButton(
                                onClick = onOpenSettings,
                                shape = RoundedCornerShape(12.dp),
                            ) {
                                Text(stringResource(R.string.offline_hidden_open_settings))
                            }
                        }
                    }
                }
            }
        } else {
            if (sections.waiting.isNotEmpty()) {
                item(key = "section_waiting") {
                    SectionLabel(stringResource(R.string.chats_section_waiting))
                }
                items(sections.waiting, key = { "wait_${it.target.key}" }) { row ->
                    ChatRowCard(
                        row = row,
                        favoritesSupported = favoritesSupported,
                        nowMs = liveNowMs,
                        onClick = onOpenApprovals,
                        onToggleFavorite = { onToggleFavorite(row.target) },
                    )
                }
            }

            if (sections.asking.isNotEmpty()) {
                item(key = "section_asking") {
                    SectionLabel(stringResource(R.string.chats_section_asking))
                }
                items(sections.asking, key = { it.target.key }) { row ->
                    ChatRowCard(
                        row = row,
                        favoritesSupported = favoritesSupported,
                        nowMs = liveNowMs,
                        onClick = { onOpenChat(row.target) },
                        onToggleFavorite = { onToggleFavorite(row.target) },
                        showQuestion = true,
                    )
                }
            }

            if (sections.favorites.isNotEmpty()) {
                item(key = "section_favorites") {
                    SectionLabel(stringResource(R.string.chats_section_favorites))
                }
                items(sections.favorites, key = { it.target.key }) { row ->
                    ChatRowCard(
                        row = row,
                        favoritesSupported = favoritesSupported,
                        nowMs = liveNowMs,
                        onClick = { onOpenChat(row.target) },
                        onToggleFavorite = { onToggleFavorite(row.target) },
                    )
                }
            }

            if (sections.recent.isNotEmpty()) {
                if (sections.waiting.isNotEmpty() || sections.asking.isNotEmpty() || sections.favorites.isNotEmpty()) {
                    item(key = "section_recent") {
                        SectionLabel(stringResource(R.string.chats_section_recent))
                    }
                }
                items(sections.recent, key = { it.target.key }) { row ->
                    ChatRowCard(
                        row = row,
                        favoritesSupported = favoritesSupported,
                        nowMs = liveNowMs,
                        onClick = { onOpenChat(row.target) },
                        onToggleFavorite = { onToggleFavorite(row.target) },
                    )
                }
            }
        }

        item(key = "chats_bottom_spacer") {
            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelMedium,
        color = KoineTheme.colors.mutedForeground,
        modifier = Modifier.padding(start = 4.dp, top = 6.dp, bottom = 2.dp),
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ChatRowCard(
    row: ChatListRow,
    favoritesSupported: Boolean,
    nowMs: Long,
    onClick: () -> Unit,
    onToggleFavorite: () -> Unit,
    showQuestion: Boolean = false,
) {
    val colors = KoineTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }
    val isWaiting = row.waitingApproval != null
    val hasUnread = row.unreadCount > 0
    val asked = row.asked?.takeIf { !isWaiting }
    val asleep = (row.target as? ChatTarget.Agent)?.let { LocalWakeActions.current.sleeping(it.identity) } != null

    Box {
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(16.dp))
                .combinedClickable(
                    onClick = onClick,
                    onLongClick = if (favoritesSupported) {
                        { menuExpanded = true }
                    } else {
                        null
                    },
                )
                .testTag("chat_row_${row.target.key}"),
            shape = RoundedCornerShape(16.dp),
            color = colors.card,
            border = BorderStroke(
                width = 1.dp,
                color = when {
                    isWaiting || asked != null -> colors.amberBorder
                    hasUnread -> colors.amberBorder
                    else -> colors.border
                },
            ),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                // Avatar with live status dot
                Box(modifier = Modifier.size(44.dp)) {
                    Box(
                        modifier = Modifier
                            .matchParentSize()
                            .then(
                                if (row.isGroup) {
                                    Modifier
                                        .clip(RoundedCornerShape(14.dp))
                                        .background(colors.brandSoft)
                                        .border(1.dp, colors.border, RoundedCornerShape(14.dp))
                                } else {
                                    Modifier
                                },
                            ),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (row.isGroup) {
                            Icon(
                                imageVector = Icons.Outlined.Groups,
                                contentDescription = null,
                                tint = colors.brandInk,
                                modifier = Modifier.size(22.dp),
                            )
                        } else {
                            AgentPicture((row.target as ChatTarget.Agent).identity, row.title, size = 44.dp)
                        }
                    }
                    Box(
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .size(12.dp)
                            .clip(CircleShape)
                            .background(colors.card)
                            .background(
                                when {
                                    isWaiting -> colors.amber
                                    row.isOnline -> colors.online
                                    else -> colors.mutedForeground.copy(alpha = 0.5f)
                                },
                            )
                            .border(2.dp, colors.card, CircleShape),
                    )
                }

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = row.title,
                            style = if (hasUnread) {
                                ChatTypography.listTitle.copy(fontWeight = FontWeight.Bold)
                            } else {
                                ChatTypography.listTitle
                            },
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (favoritesSupported && row.isFavorite) {
                            Icon(
                                imageVector = Icons.Filled.Star,
                                contentDescription = stringResource(R.string.chats_favorite_cd),
                                tint = colors.amber,
                                modifier = Modifier.size(15.dp),
                            )
                        }
                        if (row.isGroup && row.mentionsOnly) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = colors.brandSoft,
                            ) {
                                Text(
                                    text = stringResource(R.string.chats_mentions_only_badge),
                                    style = ChatTypography.listTag,
                                    color = colors.brandInk,
                                    maxLines = 1,
                                    softWrap = false,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                )
                            }
                        } else if (!row.isGroup && !isWaiting && !row.badgeTag.isNullOrBlank()) {
                            ClientIcon(
                                kind = row.badgeTag,
                                fallbackTagStyle = ChatTypography.listTag,
                            )
                        }
                    }

                    // Second line: waiting approval / (quota pause tag + last message preview) / fallback status
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        // With nothing written yet, the text beside it says so.
                        if (asleep && (!row.lastTextPreview.isNullOrBlank() || row.lastFilesCount > 0)) {
                            Text(
                                text = stringResource(R.string.agents_status_asleep),
                                style = ChatTypography.listTag.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.mutedForeground,
                                maxLines = 1,
                                softWrap = false,
                                modifier = Modifier.testTag("chat_asleep_${row.target.key}"),
                            )
                        }
                        if (!isWaiting && row.quotaPause != null) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = colors.dangerSoft,
                                border = BorderStroke(1.dp, colors.dangerBorder),
                            ) {
                                Text(
                                    text = stringResource(R.string.chats_quota_paused_tag),
                                    style = ChatTypography.listTag.copy(fontWeight = FontWeight.SemiBold),
                                    color = colors.dangerInk,
                                    maxLines = 1,
                                    softWrap = false,
                                    modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
                                )
                            }
                        }

                        if (asked != null && !showQuestion) {
                            Text(
                                text = stringResource(R.string.question_needs_answer),
                                style = ChatTypography.listTag.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.amberInk,
                                maxLines = 1,
                                softWrap = false,
                                modifier = Modifier.testTag("chat_asks_${row.target.key}"),
                            )
                        }
                        val lineText = if (asked != null && showQuestion) {
                            val question = ChatLogic.previewText(asked.text)
                            row.askedByDisplayName?.let { stringResource(R.string.chats_preview_from, it, question) }
                                ?: question
                        } else {
                            buildChatSecondLine(row)
                        }
                        Text(
                            text = lineText,
                            style = if (hasUnread && !isWaiting) {
                                ChatTypography.listPreview.copy(fontWeight = FontWeight.SemiBold)
                            } else {
                                ChatTypography.listPreview
                            },
                            color = when {
                                isWaiting -> colors.amberInk
                                hasUnread -> MaterialTheme.colorScheme.onSurface
                                else -> colors.mutedForeground
                            },
                            maxLines = if (showQuestion) 2 else 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }

                Column(
                    horizontalAlignment = Alignment.End,
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val rightTime = if (isWaiting) {
                        approvalRowTime(row.waitingApproval!!, nowMs)
                    } else {
                        formatShortTimestamp(if (asked != null && showQuestion) asked.at else row.lastAt, nowMs)
                    }
                    if (rightTime.isNotEmpty()) {
                        Text(
                            text = rightTime,
                            style = ChatTypography.listTime.copy(
                                fontWeight = if (isWaiting || hasUnread) FontWeight.SemiBold else FontWeight.Normal,
                            ),
                            color = if (isWaiting) colors.amberInk else colors.mutedForeground,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                    if (row.unreadCount > 0) {
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = colors.amber,
                        ) {
                            Text(
                                text = if (row.unreadCount > 99) "99+" else row.unreadCount.toString(),
                                style = ChatTypography.listUnreadCount,
                                color = Color(0xFF451A03),
                                maxLines = 1,
                                softWrap = false,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            )
                        }
                    }
                }
            }
        }

        if (favoritesSupported) {
            DropdownMenu(
                expanded = menuExpanded,
                onDismissRequest = { menuExpanded = false },
            ) {
                DropdownMenuItem(
                    text = {
                        Text(
                            stringResource(
                                if (row.isFavorite) R.string.chats_favorite_remove else R.string.chats_favorite_add,
                            ),
                        )
                    },
                    leadingIcon = {
                        Icon(
                            imageVector = if (row.isFavorite) Icons.Filled.Star else Icons.Outlined.StarOutline,
                            contentDescription = null,
                            tint = if (row.isFavorite) colors.amber else colors.mutedForeground,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    onClick = {
                        menuExpanded = false
                        onToggleFavorite()
                    },
                )
            }
        }
    }
}

@Composable
private fun buildChatSecondLine(row: ChatListRow): String {
    val approval = row.waitingApproval
    if (approval != null) {
        val summary = ChatLogic.previewText(approval.summary).ifBlank { approval.summary }
        when (ApprovalLogic.kindOf(approval)) {
            ApprovalKind.Plan -> return stringResource(R.string.chats_waiting_plan, summary)
            ApprovalKind.Question -> return stringResource(R.string.chats_waiting_question, summary)
            ApprovalKind.Command -> Unit
        }
        return if (approval.tool.isNotBlank()) {
            stringResource(R.string.chats_waiting_line, approval.tool, summary)
        } else {
            stringResource(R.string.chats_waiting_line_no_tool, summary)
        }
    }

    if (row.hasLastMessagePreview) {
        val body = row.lastTextPreview?.takeIf { it.isNotBlank() }
            ?: pluralStringResource(R.plurals.chats_preview_files, row.lastFilesCount, row.lastFilesCount)
        return when {
            row.lastDirection == "sent" -> stringResource(R.string.chats_preview_you, body)
            row.isGroup && !row.lastFromDisplayName.isNullOrBlank() -> {
                stringResource(R.string.chats_preview_from, row.lastFromDisplayName, body)
            }
            else -> body
        }
    }

    // Fallback when no messages yet or server is older (v0.26.0 without last_* fields)
    return if (row.isGroup) {
        val onlineStr = stringResource(
            R.string.chats_group_members_online,
            row.groupOnlineMembers,
            row.groupTotalMembers,
        )
        if (row.groupDescription.isNotBlank()) "$onlineStr · ${row.groupDescription}" else onlineStr
    } else {
        val statusStr = presenceWord((row.target as ChatTarget.Agent).identity, row.isOnline)
        if (row.subtitle.isNotBlank()) "$statusStr · ${row.subtitle}" else statusStr
    }
}

@Composable
private fun ChatRowSkeleton() {
    val colors = KoineTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(colors.border.copy(alpha = 0.6f)),
            )
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth(0.45f)
                        .height(16.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(colors.border.copy(alpha = 0.6f)),
                )
                Box(
                    modifier = Modifier
                        .fillMaxWidth(0.3f)
                        .height(12.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(colors.border.copy(alpha = 0.45f)),
                )
            }
        }
    }
}

internal fun computeScrollAnchorAfterReorder(
    oldOrder: List<Any>,
    newOrder: List<Any>,
    prevFirstVisibleKey: Any,
    wasScrolledDown: Boolean,
): Int? {
    if (!wasScrolledDown) return null
    val oldIdx = oldOrder.indexOf(prevFirstVisibleKey)
    val newIdx = newOrder.indexOf(prevFirstVisibleKey)
    if (oldIdx <= 0 || newIdx < 0) return null

    // Build index map for newOrder for O(1) lookups.
    val newIndexByKey = HashMap<Any, Int>(newOrder.size)
    newOrder.forEachIndexed { idx, key -> newIndexByKey[key] = idx }

    fun overtookSomethingAbove(oldPos: Int, newPos: Int): Boolean {
        for (i in 0 until oldPos) {
            val aboveKey = oldOrder[i]
            val aboveNewPos = newIndexByKey[aboveKey]
            if (aboveNewPos != null && aboveNewPos > newPos) {
                return true
            }
        }
        return false
    }

    // Only intervene if the previously first-visible chat actually overtook an item above it
    // (NOT when an item above simply disappeared, like a resolved approval).
    if (!overtookSomethingAbove(oldIdx, newIdx)) return null

    // Anchor to the first subsequent item from oldOrder that did NOT itself overtake anything above it.
    for (i in (oldIdx + 1) until oldOrder.size) {
        val candidateKey = oldOrder[i]
        val candNewIdx = newIndexByKey[candidateKey] ?: continue
        if (!overtookSomethingAbove(i, candNewIdx)) {
            return candNewIdx
        }
    }
    return null
}

/** How long ago it was asked if it also waits in its terminal; if not, how long is left. */
@Composable
private fun approvalRowTime(approval: ApprovalItem, nowMs: Long): String =
    ApprovalLogic.minutesSinceAsked(approval, nowMs)?.let { shortAge(it) }
        ?: formatApprovalCountdown(approval.expiresAt, nowMs)

internal fun formatApprovalCountdown(expiresAtIso: String, nowMs: Long = System.currentTimeMillis()): String {
    val expMs = runCatching { Instant.parse(expiresAtIso).toEpochMilli() }.getOrNull() ?: return ""
    val secs = ((expMs - nowMs) / 1000L).coerceAtLeast(0L)
    if (secs <= 0L) return "0s"
    val mins = secs / 60L
    val remSecs = secs % 60L
    return if (mins > 0L) "${mins}m ${remSecs}s" else "${remSecs}s"
}

internal fun formatShortTimestamp(iso: String, nowMs: Long = System.currentTimeMillis()): String {
    if (iso.isBlank()) return ""
    val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    val zone = ZoneId.systemDefault()
    val local = instant.atZone(zone)
    val now = Instant.ofEpochMilli(nowMs).atZone(zone)
    return if (local.toLocalDate() == now.toLocalDate()) {
        DateTimeFormatter.ofPattern("HH:mm").format(local)
    } else {
        DateTimeFormatter.ofPattern("d MMM").format(local)
    }
}
