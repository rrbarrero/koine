package dev.koine.android.ui.chats

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.launch

@Composable
fun StarredMessagesScreen(
    messages: List<ChatMessage>,
    limit: Int,
    filterChat: ChatTarget?,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    isLoading: Boolean,
    errorMessage: String?,
    onSelectFilter: (ChatTarget?) -> Unit,
    onOpenMessage: (ChatMessage) -> Unit,
    onUnstarMessage: (ChatMessage) -> Unit,
    onRefresh: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    /** The whole text: this list may bring only its beginning. Null if it could not be read. */
    onWholeText: suspend (ChatMessage) -> String? = { m -> m.text.takeUnless { m.truncated } },
) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var selectingText by remember { mutableStateOf<String?>(null) }
    selectingText?.let { text ->
        SelectMessageTextDialog(text = text, onDismiss = { selectingText = null })
    }

    val chatOptions = remember(messages, filterChat, cards, groups) {
        val map = LinkedHashMap<String, ChatTarget>()
        for (m in messages) {
            val target = StarredLogic.messageChatTarget(m)
            map.putIfAbsent(target.key, target)
        }
        if (filterChat != null) {
            map.putIfAbsent(filterChat.key, filterChat)
        }
        map.values.sortedBy { resolveChatDisplayName(it, cards, groups).lowercase() }
    }

    val shown = remember(messages, filterChat) {
        StarredLogic.filterByChat(messages, filterChat)
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
    ) {
        // Top bar
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card)
                .statusBarsPadding(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.chats_back_cd),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }

                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.starred_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (!isLoading || messages.isNotEmpty()) {
                        val countStr = if (shown.size == 1) {
                            stringResource(R.string.starred_count_one)
                        } else {
                            stringResource(R.string.starred_count_many, shown.size)
                        }
                        val sub = if (StarredLogic.shouldShowLimitWarning(messages.size, limit)) {
                            "$countStr · ${stringResource(R.string.starred_limit_usage, messages.size, limit)}"
                        } else {
                            countStr
                        }
                        Text(
                            text = sub,
                            style = ChatTypography.threadMeta,
                            color = colors.mutedForeground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                IconButton(onClick = onRefresh) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.chats_refresh_cd),
                        tint = colors.mutedForeground,
                    )
                }
            }

            // Chat filter chips
            if (chatOptions.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = filterChat == null,
                        onClick = { onSelectFilter(null) },
                        label = { Text(stringResource(R.string.starred_all_chats)) },
                        colors = FilterChipDefaults.filterChipColors(
                            selectedContainerColor = colors.brandSoft,
                            selectedLabelColor = colors.brandInk,
                        ),
                    )
                    for (option in chatOptions) {
                        val label = resolveChatDisplayName(option, cards, groups)
                        FilterChip(
                            selected = filterChat?.key == option.key,
                            onClick = { onSelectFilter(option) },
                            label = {
                                Text(
                                    text = label,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = colors.brandSoft,
                                selectedLabelColor = colors.brandInk,
                            ),
                        )
                    }
                }
            }

            if (errorMessage != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.dangerSoft)
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ErrorOutline,
                        contentDescription = null,
                        tint = colors.dangerInk,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.dangerInk,
                    )
                }
            }

            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(colors.border),
            )
        }

        // Body
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .navigationBarsPadding(),
        ) {
            when {
                isLoading && messages.isEmpty() -> {
                    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(color = colors.brand)
                    }
                }
                shown.isEmpty() -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(28.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = when {
                                errorMessage != null && messages.isEmpty() ->
                                    stringResource(R.string.starred_load_failed)
                                filterChat != null ->
                                    stringResource(R.string.starred_empty_chat)
                                else ->
                                    stringResource(R.string.starred_empty_all)
                            },
                            style = ChatTypography.messageBody,
                            color = colors.mutedForeground,
                            textAlign = TextAlign.Center,
                        )
                    }
                }
                else -> {
                    LazyColumn(
                        modifier = Modifier
                            .fillMaxSize()
                            .testTag("starred_list"),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        items(
                            items = shown,
                            key = { msg -> "${StarredLogic.messageChatTarget(msg).key}:${StarredLogic.messageKey(msg)}" },
                        ) { msg ->
                            StarredMessageCard(
                                message = msg,
                                showChatName = filterChat == null,
                                cards = cards,
                                groups = groups,
                                onOpen = { onOpenMessage(msg) },
                                onUnstar = { onUnstarMessage(msg) },
                                onCopy = { scope.launch { onWholeText(msg)?.let { copyMessageText(context, it) } } },
                                onSelect = { scope.launch { onWholeText(msg)?.let { selectingText = it } } },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun StarredMessageCard(
    message: ChatMessage,
    showChatName: Boolean,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
    onOpen: () -> Unit,
    onUnstar: () -> Unit,
    onCopy: () -> Unit,
    onSelect: () -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    val colors = KoineTheme.colors
    val target = StarredLogic.messageChatTarget(message)
    val chatLabel = resolveChatDisplayName(target, cards, groups)
    val senderLabel = if (message.isSent) {
        stringResource(R.string.notif_reply_me)
    } else {
        val rawFrom = message.from.ifBlank { message.peer }
        cards[rawFrom]?.displayName
            ?: cards["${rawFrom.substringBefore(':', "default")}:$rawFrom"]?.displayName
            ?: rawFrom.substringAfter(':', rawFrom)
    }
    val dateLabel = formatStarredTimestamp(message.at)
    val preview = message.text.trim().replace(Regex("\\s+"), " ").let {
        if (message.truncated && it.isNotEmpty()) "$it…" else it
    }

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .combinedClickable(
                onLongClickLabel = stringResource(R.string.starred_message_actions_cd),
                onLongClick = { menuExpanded = true },
                onClick = onOpen,
            )
            .testTag("starred_card_${StarredLogic.messageKey(message)}"),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 14.dp, top = 12.dp, end = 6.dp, bottom = 12.dp),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = senderLabel,
                        style = ChatTypography.listTitle.copy(fontWeight = FontWeight.SemiBold),
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (showChatName && (!message.group.isNullOrBlank() || message.isSent)) {
                        Text(
                            text = "› $chatLabel",
                            style = ChatTypography.threadMeta,
                            color = colors.mutedForeground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    if (dateLabel.isNotEmpty()) {
                        Text(
                            text = dateLabel,
                            style = ChatTypography.threadMeta,
                            color = colors.mutedForeground,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                }

                if (preview.isNotEmpty()) {
                    Text(
                        text = preview,
                        style = ChatTypography.listPreview,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (message.attachments.isNotEmpty()) {
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        for (att in message.attachments) {
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = colors.cardSubtle,
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.Description,
                                        contentDescription = null,
                                        tint = if (att.available) colors.mutedForeground else colors.mutedForeground.copy(alpha = 0.5f),
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = if (att.available) {
                                            att.name
                                        } else {
                                            "${att.name} (${stringResource(R.string.starred_attachment_unavailable)})"
                                        },
                                        style = ChatTypography.threadMeta,
                                        color = if (att.available) colors.mutedForeground else colors.mutedForeground.copy(alpha = 0.6f),
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                }
            }

            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                IconButton(
                    onClick = onUnstar,
                    modifier = Modifier.testTag("unstar_btn_${StarredLogic.messageKey(message)}"),
                ) {
                    Icon(
                        imageVector = Icons.Filled.Star,
                        contentDescription = stringResource(R.string.starred_unstar_action),
                        tint = colors.amber,
                    )
                }
                Box {
                    IconButton(
                        onClick = { menuExpanded = true },
                        modifier = Modifier.testTag("starred_menu_${StarredLogic.messageKey(message)}"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.MoreVert,
                            contentDescription = stringResource(R.string.starred_message_actions_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                    MessageActionsMenu(
                        expanded = menuExpanded,
                        message = message,
                        onDismiss = { menuExpanded = false },
                        onCopy = onCopy,
                        onSelect = onSelect,
                        onToggleStar = onUnstar,
                    )
                }
            }
        }
    }
}

private fun resolveChatDisplayName(
    target: ChatTarget,
    cards: Map<String, AgentCard>,
    groups: List<GroupInfo>,
): String {
    return when (target) {
        is ChatTarget.Agent -> cards[target.identity]?.displayName
            ?: target.identity.substringAfter(':', target.identity)
        is ChatTarget.Group -> groups.find { it.id == target.groupId }?.displayName
            ?: target.name
    }
}

private val STARRED_DATE_FORMATTER: DateTimeFormatter = DateTimeFormatter.ofPattern("d MMM, HH:mm")

private fun formatStarredTimestamp(iso: String): String {
    if (iso.isBlank()) return ""
    val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    return STARRED_DATE_FORMATTER.format(instant.atZone(ZoneId.systemDefault()))
}
