package dev.koine.android.ui.chats

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.AttachFile
import androidx.compose.material.icons.outlined.Bookmarks
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.koine.android.R
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.FailedOutgoingMessage
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.model.PendingAttachment
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.components.ChatWaitingAlertsBar
import dev.koine.android.ui.components.AgentPicture
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.wake.AsleepBar
import dev.koine.android.ui.wake.LocalWakeActions
import dev.koine.android.ui.speech.ReadAloudButton
import dev.koine.android.ui.norms.NormNoticeBar
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.launch

@Composable
fun ChatThreadScreen(
    target: ChatTarget,
    title: String,
    subtitle: String,
    isOnline: Boolean,
    group: GroupInfo?,
    cards: Map<String, AgentCard>,
    messages: List<ChatMessage>,
    failedMessages: List<FailedOutgoingMessage>,
    attachmentsEnabled: Boolean,
    draftText: String,
    pendingAttachments: List<PendingAttachment>,
    isLoading: Boolean,
    isSending: Boolean,
    errorMessage: String?,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
    onDraftChange: (String) -> Unit,
    onPickAttachment: () -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onSend: () -> Unit,
    onRetryFailed: (FailedOutgoingMessage) -> Unit,
    onDiscardFailed: (String) -> Unit,
    onDownloadAttachment: (MessageAttachment) -> Unit,
    onOpenGroupDetail: () -> Unit = {},
    onOpenAgentDetail: () -> Unit = {},
    favoritesSupported: Boolean = false,
    isFavorite: Boolean = false,
    onToggleFavorite: () -> Unit = {},
    isHistoryView: Boolean = false,
    moreBefore: Boolean = false,
    moreAfter: Boolean = false,
    isLoadingContext: Boolean = false,
    highlightedMessageKey: String? = null,
    onToggleStarMessage: (ChatMessage) -> Unit = {},
    onPutQuestionAway: (ChatMessage) -> Unit = {},
    onOpenStarredInChat: () -> Unit = {},
    onLoadOlderContext: () -> Unit = {},
    onLoadNewerContext: () -> Unit = {},
    onReturnToLatest: () -> Unit = {},
    waitingAlerts: List<WaitingAlert> = emptyList(),
    hostLabels: Map<String, String> = emptyMap(),
    hasConsoleAvailable: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val totalItems = messages.size + failedMessages.size
    val listState = rememberLazyListState(
        initialFirstVisibleItemIndex = (totalItems - 1).coerceAtLeast(0),
    )
    val coroutineScope = rememberCoroutineScope()
    val showScrollToBottom by remember {
        derivedStateOf {
            val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            totalItems > 0 && lastVisible < totalItems - 2
        }
    }

    ChatThreadScrollEffect(
        targetKey = target.key,
        listState = listState,
        messages = messages,
        totalItems = totalItems,
        highlightedMessageKey = highlightedMessageKey,
        isHistoryView = isHistoryView,
        moreBefore = moreBefore,
        showScrollToBottom = showScrollToBottom,
    )

    val mentionedIds = remember(group, cards, draftText) {
        if (group != null) ChatLogic.mentionedMembers(group, cards, draftText) else emptyList()
    }
    val groupTargets = remember(group, mentionedIds) {
        if (group == null) {
            emptyList()
        } else if (mentionedIds.isNotEmpty()) {
            mentionedIds
        } else {
            group.members
        }
    }
    val reachableMembers = remember(group, groupTargets, cards) {
        if (group == null) {
            emptyList()
        } else {
            groupTargets.filter { cards["${group.namespace}:$it"]?.online == true }
        }
    }
    val offlineMembers = remember(group, groupTargets, cards) {
        if (group == null) {
            emptyList()
        } else {
            groupTargets.filter { cards["${group.namespace}:$it"]?.online != true }
        }
    }

    // Kept here and not in its bubble, which leaves the list when new messages push it out.
    var selectingText by remember(target.key) { mutableStateOf<String?>(null) }
    selectingText?.let { text ->
        SelectMessageTextDialog(text = text, onDismiss = { selectingText = null })
    }

    val canSend = !isSending &&
        (draftText.isNotBlank() || pendingAttachments.isNotEmpty()) &&
        if (group != null) reachableMembers.isNotEmpty() else isOnline

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .imePadding(),
    ) {
        // Top app bar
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

                val agentKind = if (group == null && target is ChatTarget.Agent) {
                    cards[target.identity]?.kind?.trim()?.takeIf { it.isNotEmpty() }
                } else {
                    null
                }
                val titleRowMinHeight = with(LocalDensity.current) { 22.sp.toDp() }
                val headerClick: (() -> Unit)? = when {
                    group != null -> onOpenGroupDetail
                    target is ChatTarget.Agent -> onOpenAgentDetail
                    else -> null
                }

                val headerClickLabel = when {
                    group != null -> stringResource(R.string.groups_detail_cd)
                    target is ChatTarget.Agent -> stringResource(R.string.agent_detail_open_cd)
                    else -> null
                }

                Row(
                    modifier = Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(12.dp))
                        .then(
                            if (headerClick != null) {
                                Modifier
                                    .clickable(onClickLabel = headerClickLabel, onClick = headerClick)
                                    .testTag(
                                        if (group != null) "group_detail_header" else "agent_detail_header",
                                    )
                            } else {
                                Modifier
                            },
                        )
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(38.dp)
                            .then(
                                if (group != null) {
                                    Modifier
                                        .clip(RoundedCornerShape(12.dp))
                                        .background(colors.brandSoft)
                                        .border(1.dp, colors.border, RoundedCornerShape(12.dp))
                                } else {
                                    Modifier
                                },
                            ),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (group != null) {
                            Icon(
                                imageVector = Icons.Outlined.Groups,
                                contentDescription = null,
                                tint = colors.brandInk,
                                modifier = Modifier.size(20.dp),
                            )
                        } else if (target is ChatTarget.Agent) {
                            AgentPicture(target.identity, title, size = 38.dp)
                        }
                    }

                    Column(modifier = Modifier.weight(1f)) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = titleRowMinHeight),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.titleMedium,
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            if (agentKind != null) {
                                ClientIcon(
                                    kind = agentKind,
                                    fallbackTagStyle = ChatTypography.listTag,
                                )
                            }
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(if (isOnline) colors.online else colors.mutedForeground.copy(alpha = 0.5f)),
                            )
                            Text(
                                text = subtitle,
                                style = ChatTypography.threadMeta,
                                color = colors.mutedForeground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                if (favoritesSupported) {
                    IconButton(
                        onClick = onToggleFavorite,
                        modifier = Modifier.testTag("chat_favorite_btn"),
                    ) {
                        Icon(
                            imageVector = if (isFavorite) Icons.Filled.Star else Icons.Outlined.StarOutline,
                            contentDescription = stringResource(
                                if (isFavorite) R.string.chats_favorite_remove else R.string.chats_favorite_add,
                            ),
                            tint = if (isFavorite) colors.amber else colors.mutedForeground,
                        )
                    }
                }

                if (group != null) {
                    IconButton(
                        onClick = onOpenGroupDetail,
                        modifier = Modifier.testTag("group_detail_btn"),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Info,
                            contentDescription = stringResource(R.string.groups_detail_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                }

                IconButton(
                    onClick = onOpenStarredInChat,
                    modifier = Modifier.testTag("chat_starred_btn"),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Bookmarks,
                        contentDescription = stringResource(R.string.starred_chat_open_cd),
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

            if (group == null && target is ChatTarget.Agent) {
                val agentWaits = remember(waitingAlerts, target.identity) {
                    WaitingLogic.waitsForAgent(waitingAlerts, target.identity)
                }
                if (agentWaits.isNotEmpty()) {
                    val machineLabel = remember(target.identity, cards, hostLabels) {
                        WaitingLogic.resolveMachineLabel(target.identity, cards, hostLabels)
                    }
                    ChatWaitingAlertsBar(
                        alerts = agentWaits,
                        machineLabel = machineLabel,
                        hasConsoleAvailable = hasConsoleAvailable,
                    )
                }
            }

            val asleep = target is ChatTarget.Agent && LocalWakeActions.current.sleeping(target.identity) != null
            if (asleep) {
                AsleepBar(
                    (target as ChatTarget.Agent).identity,
                    title,
                    Modifier.padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
                    note = stringResource(R.string.wake_draft_stays),
                )
            }
            if (group == null && !isOnline && !asleep) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.amberSoft)
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ErrorOutline,
                        contentDescription = null,
                        tint = colors.amberInk,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = stringResource(R.string.chats_offline_banner),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.amberInk,
                    )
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

        // Message list + floating scroll-to-bottom button
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
        ) {
            if (isLoading && messages.isEmpty() && failedMessages.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = colors.brand)
                }
            } else if (messages.isEmpty() && failedMessages.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(28.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.chats_empty_thread),
                        style = ChatTypography.messageBody,
                        color = colors.mutedForeground,
                    )
                }
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .fillMaxSize()
                        .testTag("chat_thread_list"),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (isHistoryView && moreBefore) {
                        item(key = "history_more_before") {
                            Box(
                                modifier = Modifier.fillMaxWidth(),
                                contentAlignment = Alignment.Center,
                            ) {
                                TextButton(
                                    onClick = onLoadOlderContext,
                                    enabled = !isLoadingContext,
                                    modifier = Modifier.testTag("load_older_context_btn"),
                                ) {
                                    Text(stringResource(R.string.starred_show_older))
                                }
                            }
                        }
                    }

                    itemsIndexed(
                        items = messages,
                        key = { _, msg -> "${msg.direction}:${msg.id}:${msg.peer}" },
                        contentType = { _, msg -> if (msg.isSent) "msg_sent" else "msg_received" },
                    ) { index, msg ->
                        val prev = if (index > 0) messages[index - 1] else null
                        val currentDay = parseLocalDate(msg.at)
                        val prevDay = prev?.let { parseLocalDate(it.at) }
                        if (msg.gapBefore && (isHistoryView || msg.isStarred || prev?.isStarred == true)) {
                            GapSeparator()
                            Spacer(Modifier.height(6.dp))
                        }
                        if (currentDay != null && currentDay != prevDay) {
                            DaySeparator(date = currentDay)
                            Spacer(Modifier.height(6.dp))
                        }
                        MessageBubble(
                            message = msg,
                            group = group,
                            cards = cards,
                            isHighlighted = highlightedMessageKey != null &&
                                StarredLogic.messageKey(msg) == highlightedMessageKey,
                            onToggleStar = { onToggleStarMessage(msg) },
                            onSelect = { selectingText = msg.text },
                            onPutQuestionAway = { onPutQuestionAway(msg) },
                            onDownloadAttachment = onDownloadAttachment,
                        )
                    }

                    if (isHistoryView && moreAfter) {
                        item(key = "history_more_after") {
                            Box(
                                modifier = Modifier.fillMaxWidth(),
                                contentAlignment = Alignment.Center,
                            ) {
                                TextButton(
                                    onClick = onLoadNewerContext,
                                    enabled = !isLoadingContext,
                                    modifier = Modifier.testTag("load_newer_context_btn"),
                                ) {
                                    Text(stringResource(R.string.starred_show_newer))
                                }
                            }
                        }
                    }

                    itemsIndexed(
                        items = failedMessages,
                        key = { _, failed -> "failed:${failed.localId}" },
                    ) { _, failed ->
                        FailedMessageBubble(
                            failed = failed,
                            onRetry = { onRetryFailed(failed) },
                            onDiscard = { onDiscardFailed(failed.localId) },
                        )
                    }
                }
            }

            androidx.compose.animation.AnimatedVisibility(
                visible = isHistoryView || showScrollToBottom,
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(14.dp),
            ) {
                if (isHistoryView) {
                    Button(
                        onClick = onReturnToLatest,
                        shape = RoundedCornerShape(999.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.brand,
                            contentColor = Color.White,
                        ),
                        modifier = Modifier.testTag("return_latest_btn"),
                    ) {
                        Text(
                            text = stringResource(R.string.starred_latest_messages),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                } else {
                    SmallFloatingActionButton(
                        onClick = {
                            coroutineScope.launch {
                                if (totalItems > 0) listState.animateScrollToItem(totalItems - 1)
                            }
                        },
                        containerColor = colors.card,
                        contentColor = colors.brandInk,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.KeyboardArrowDown,
                            contentDescription = stringResource(R.string.chats_scroll_bottom_cd),
                        )
                    }
                }
            }
        }

        NormNoticeBar(Modifier.padding(horizontal = 12.dp, vertical = 6.dp))

        // Composer area
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card)
                .navigationBarsPadding(),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(colors.border),
            )

            // Group recipients + quick @mention chips
            if (group != null) {
                GroupRecipientsStrip(
                    group = group,
                    cards = cards,
                    mentionedIds = mentionedIds,
                    reachableIds = reachableMembers,
                    offlineIds = offlineMembers,
                    onInsertMention = { alias ->
                        val sep = if (draftText.isEmpty() || draftText.endsWith(" ")) "" else " "
                        onDraftChange("$draftText$sep@$alias ")
                    },
                )
            }

            // Pending attachments strip
            if (pendingAttachments.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (att in pendingAttachments) {
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = colors.brandSoft,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Row(
                                modifier = Modifier.padding(start = 10.dp, top = 4.dp, end = 4.dp, bottom = 4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.Description,
                                    contentDescription = null,
                                    tint = colors.brandInk,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = att.name,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.brandInk,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.widthIn(max = 160.dp),
                                )
                                IconButton(
                                    onClick = { onRemoveAttachment(att.uriString) },
                                    modifier = Modifier.size(28.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.Close,
                                        contentDescription = stringResource(R.string.chats_remove_attachment_cd),
                                        tint = colors.brandInk,
                                        modifier = Modifier.size(15.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (attachmentsEnabled) {
                    IconButton(
                        onClick = onPickAttachment,
                        enabled = !isSending && pendingAttachments.size < 10,
                        modifier = Modifier.size(48.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.AttachFile,
                            contentDescription = stringResource(R.string.chats_attach_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                }

                OutlinedTextField(
                    value = draftText,
                    onValueChange = onDraftChange,
                    textStyle = ChatTypography.composerInput,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("chat_composer_input"),
                    placeholder = {
                        Text(
                            text = stringResource(
                                if (group != null) R.string.chats_composer_group_placeholder else R.string.chats_composer_placeholder,
                            ),
                            style = ChatTypography.composerInput,
                        )
                    },
                    maxLines = 5,
                    shape = RoundedCornerShape(16.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.inputBorder,
                        focusedContainerColor = colors.cardSubtle,
                        unfocusedContainerColor = colors.cardSubtle,
                    ),
                )

                Surface(
                    shape = CircleShape,
                    color = if (canSend) colors.brand else colors.border,
                    modifier = Modifier
                        .size(48.dp)
                        .clip(CircleShape)
                        .clickable(enabled = canSend, onClick = onSend)
                        .testTag("chat_send_btn"),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        if (isSending) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(20.dp),
                                strokeWidth = 2.dp,
                                color = Color.White,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.Send,
                                contentDescription = stringResource(R.string.chats_send_cd),
                                tint = if (canSend) Color.White else colors.mutedForeground,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ChatThreadScrollEffect(
    targetKey: String,
    listState: androidx.compose.foundation.lazy.LazyListState,
    messages: List<ChatMessage>,
    totalItems: Int,
    highlightedMessageKey: String?,
    isHistoryView: Boolean,
    moreBefore: Boolean,
    showScrollToBottom: Boolean,
) {
    var hasScrolledInitially by remember(targetKey) { mutableStateOf(false) }
    var jumpedToHighlightKey by remember(targetKey, highlightedMessageKey) { mutableStateOf<String?>(null) }
    var prevMessages by remember(targetKey) { mutableStateOf(messages) }
    var prevHadMoreBefore by remember(targetKey) { mutableStateOf(isHistoryView && moreBefore) }
    var prevTotalItems by remember(targetKey) { mutableStateOf(0) }
    var prevIsHistoryView by remember(targetKey) { mutableStateOf(isHistoryView) }

    LaunchedEffect(messages, totalItems, highlightedMessageKey, isHistoryView, moreBefore) {
        val curHasMoreBefore = isHistoryView && moreBefore
        if (highlightedMessageKey != null && jumpedToHighlightKey != highlightedMessageKey) {
            val matchIdx = messages.indexOfFirst { StarredLogic.messageKey(it) == highlightedMessageKey }
            if (matchIdx >= 0) {
                val offset = if (curHasMoreBefore) 1 else 0
                listState.scrollToItem(matchIdx + offset)
                jumpedToHighlightKey = highlightedMessageKey
                hasScrolledInitially = true
                prevMessages = messages
                prevHadMoreBefore = curHasMoreBefore
                prevTotalItems = totalItems
                prevIsHistoryView = isHistoryView
                return@LaunchedEffect
            }
        }
        if (isHistoryView && prevMessages.isNotEmpty() && messages.size > prevMessages.size) {
            val oldFirstKey = StarredLogic.messageKey(prevMessages.first())
            val newIdxOfOldFirst = messages.indexOfFirst { StarredLogic.messageKey(it) == oldFirstKey }
            if (newIdxOfOldFirst > 0) {
                val headerDelta = (if (curHasMoreBefore) 1 else 0) - (if (prevHadMoreBefore) 1 else 0)
                val shifted = (listState.firstVisibleItemIndex + newIdxOfOldFirst + headerDelta).coerceAtLeast(0)
                listState.scrollToItem(shifted, listState.firstVisibleItemScrollOffset)
                prevMessages = messages
                prevHadMoreBefore = curHasMoreBefore
                prevTotalItems = totalItems
                prevIsHistoryView = isHistoryView
                return@LaunchedEffect
            }
        }
        val exitedHistoryView = prevIsHistoryView && !isHistoryView
        val previousTotal = prevTotalItems
        prevMessages = messages
        prevHadMoreBefore = curHasMoreBefore
        prevTotalItems = totalItems
        prevIsHistoryView = isHistoryView
        if (totalItems > 0 && !isHistoryView) {
            if (!hasScrolledInitially || exitedHistoryView) {
                listState.scrollToItem(totalItems - 1, scrollOffset = 10_000)
                hasScrolledInitially = true
            } else if (totalItems > previousTotal) {
                listState.animateScrollToItem(totalItems - 1, scrollOffset = 10_000)
            }
        }
    }

    val imeBottom = WindowInsets.ime.getBottom(LocalDensity.current)
    LaunchedEffect(imeBottom > 0) {
        if (imeBottom > 0 && totalItems > 0 && !isHistoryView && !showScrollToBottom) {
            listState.scrollToItem(totalItems - 1, scrollOffset = 10_000)
        }
    }
}

@Composable
private fun GroupRecipientsStrip(
    group: GroupInfo,
    cards: Map<String, AgentCard>,
    mentionedIds: List<String>,
    reachableIds: List<String>,
    offlineIds: List<String>,
    onInsertMention: (String) -> Unit,
) {
    val colors = KoineTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.cardSubtle)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = stringResource(R.string.chats_group_to_prefix),
                style = ChatTypography.threadMeta,
                color = colors.mutedForeground,
            )
            if (mentionedIds.isNotEmpty()) {
                for (id in reachableIds) {
                    val name = cards["${group.namespace}:$id"]?.displayName ?: id
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = colors.brandSoft,
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(6.dp)
                                    .clip(CircleShape)
                                    .background(colors.online),
                            )
                            Text(
                                text = "@$name",
                                style = ChatTypography.threadBadge,
                                color = colors.brandInk,
                            )
                        }
                    }
                }
            } else if (reachableIds.isNotEmpty()) {
                val label = if (reachableIds.size == group.members.size) {
                    stringResource(R.string.chats_group_to_everyone_all, reachableIds.size)
                } else {
                    stringResource(R.string.chats_group_to_everyone_online, reachableIds.size, group.members.size)
                }
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = colors.onlineSoft,
                ) {
                    Text(
                        text = label,
                        style = ChatTypography.threadBadge,
                        color = colors.onlineInk,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            } else {
                Text(
                    text = stringResource(R.string.chats_group_to_nobody),
                    style = ChatTypography.threadBadge,
                    color = colors.dangerInk,
                )
            }

            if (offlineIds.isNotEmpty()) {
                val names = offlineIds.joinToString(", ") { id ->
                    cards["${group.namespace}:$id"]?.displayName ?: id
                }
                Text(
                    text = "· ${stringResource(R.string.chats_group_offline_skipped, names)}",
                    style = ChatTypography.threadMeta,
                    color = colors.mutedForeground,
                )
            }
        }

        // Quick @mention chips when mentions_only is enabled
        if (group.mentionsChoose && group.members.isNotEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                for (memberId in group.members) {
                    val card = cards["${group.namespace}:$memberId"]
                    val name = card?.displayName ?: memberId
                    val online = card?.online == true
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onInsertMention(name) },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(6.dp)
                                    .clip(CircleShape)
                                    .background(if (online) colors.online else colors.mutedForeground.copy(alpha = 0.4f)),
                            )
                            Text(
                                text = "@$name",
                                style = ChatTypography.threadBadge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MessageBubble(
    message: ChatMessage,
    group: GroupInfo?,
    cards: Map<String, AgentCard>,
    isHighlighted: Boolean = false,
    onToggleStar: () -> Unit = {},
    onSelect: () -> Unit = {},
    onPutQuestionAway: () -> Unit = {},
    onDownloadAttachment: (MessageAttachment) -> Unit,
) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    val isSent = message.isSent
    var menuExpanded by remember { mutableStateOf(false) }
    var pressedAt by remember { mutableStateOf<Offset?>(null) }
    val onCopy = { copyMessageText(context, message.text) }
    val actionsLabel = stringResource(R.string.starred_message_actions_cd)
    val copyLabel = stringResource(R.string.message_copy)
    val selectLabel = stringResource(R.string.message_select)

    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = if (isSent) Alignment.End else Alignment.Start,
    ) {
        // Sender header in group chats (for received messages) or FYI pill
        if (!isSent && (group != null || message.fyi)) {
            Row(
                modifier = Modifier.padding(start = 6.dp, bottom = 3.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (group != null) {
                    val senderId = message.from.ifBlank { message.peer }
                    val senderName = cards[senderId]?.displayName
                        ?: cards["${group.namespace}:$senderId"]?.displayName
                        ?: senderId.substringAfter(':', senderId)
                    Text(
                        text = senderName,
                        style = ChatTypography.senderName,
                        color = colors.mutedForeground,
                    )
                }
                if (message.fyi) {
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = colors.cardSubtle,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Text(
                            text = stringResource(R.string.chats_fyi_badge),
                            style = ChatTypography.threadBadge,
                            color = colors.mutedForeground,
                            maxLines = 1,
                            softWrap = false,
                            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
                        )
                    }
                }
            }
        }

        Box {
        Surface(
            modifier = Modifier
                .widthIn(max = 320.dp)
                .onLongPressAnywhere {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    pressedAt = it
                }
                .testTag("msg_bubble_${StarredLogic.messageKey(message)}"),
            shape = RoundedCornerShape(
                topStart = 18.dp,
                topEnd = 18.dp,
                bottomStart = if (isSent) 18.dp else 6.dp,
                bottomEnd = if (isSent) 6.dp else 18.dp,
            ),
            color = if (isSent) colors.brand else colors.card,
            border = when {
                isHighlighted -> BorderStroke(2.dp, colors.amber)
                isSent -> null
                else -> BorderStroke(1.dp, colors.border)
            },
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (message.question && !isSent) {
                    Surface(shape = RoundedCornerShape(6.dp), color = colors.amberSoft, border = BorderStroke(1.dp, colors.amberBorder)) {
                        Text(
                            text = stringResource(R.string.question_needs_answer),
                            style = ChatTypography.threadBadge,
                            color = colors.amberInk,
                            modifier = Modifier
                                .padding(horizontal = 6.dp, vertical = 2.dp)
                                .testTag("msg_question_${StarredLogic.messageKey(message)}"),
                        )
                    }
                }
                if (message.text.isNotBlank()) {
                    SafeMarkdownText(
                        markdown = message.text,
                        textColor = if (isSent) Color.White else MaterialTheme.colorScheme.onSurface,
                        isOnBrandSurface = isSent,
                        // For TalkBack: the message is one thing, with its actions by name.
                        modifier = Modifier.semantics(mergeDescendants = true) {
                            onLongClick(label = actionsLabel) {
                                menuExpanded = true
                                true
                            }
                            customActions = listOf(
                                CustomAccessibilityAction(copyLabel) { onCopy(); true },
                                CustomAccessibilityAction(selectLabel) { onSelect(); true },
                            )
                        },
                    )
                }

                for (att in message.attachments) {
                    AttachmentChip(
                        attachment = att,
                        isOnBrandSurface = isSent,
                        onClick = { onDownloadAttachment(att) },
                    )
                }

                Row(
                    modifier = Modifier.align(Alignment.End).then(
                        if (isSent) Modifier else Modifier.height(26.dp),
                    ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (isSent && group != null && message.peers.isNotEmpty()) {
                        val names = message.peers.joinToString(", ") { peerId ->
                            cards["${group.namespace}:$peerId"]?.displayName ?: peerId
                        }
                        Text(
                            text = "→ $names",
                            style = ChatTypography.threadMeta,
                            color = Color.White.copy(alpha = 0.78f),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 180.dp),
                        )
                    }
                    if (!isSent) ReadAloudButton(message)
                    if (message.isStarred) {
                        Icon(
                            imageVector = Icons.Filled.Star,
                            contentDescription = stringResource(R.string.starred_badge_cd),
                            tint = if (isSent) Color(0xFFFDE68A) else colors.amber,
                            modifier = Modifier
                                .size(14.dp)
                                .testTag("msg_star_${StarredLogic.messageKey(message)}"),
                        )
                    }
                    val time = formatTimeOnly(message.at)
                    if (time.isNotEmpty()) {
                        Text(
                            text = time,
                            style = ChatTypography.threadMeta,
                            color = if (isSent) Color.White.copy(alpha = 0.78f) else colors.mutedForeground,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                    Box {
                        IconButton(
                            onClick = { menuExpanded = true },
                            modifier = Modifier
                                .size(24.dp)
                                .testTag("msg_menu_${StarredLogic.messageKey(message)}"),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.starred_message_actions_cd),
                                tint = if (isSent) Color.White.copy(alpha = 0.85f) else colors.mutedForeground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        MessageActionsMenu(
                            expanded = menuExpanded,
                            message = message,
                            onDismiss = { menuExpanded = false },
                            onCopy = onCopy,
                            onSelect = onSelect,
                            onToggleStar = onToggleStar,
                            onPutQuestionAway = onPutQuestionAway,
                        )
                    }
                }
            }
        }
        // The same menu, where the finger is: in a long message the button may be out of sight.
        val at = pressedAt
        Box(modifier = Modifier.offset { at?.let { IntOffset(it.x.toInt(), it.y.toInt()) } ?: IntOffset.Zero }) {
            MessageActionsMenu(
                expanded = at != null,
                message = message,
                onDismiss = { pressedAt = null },
                onCopy = onCopy,
                onSelect = onSelect,
                onToggleStar = onToggleStar,
                onPutQuestionAway = onPutQuestionAway,
            )
        }
        }
    }
}

@Composable
private fun AttachmentChip(
    attachment: MessageAttachment,
    isOnBrandSurface: Boolean,
    onClick: () -> Unit,
) {
    val colors = KoineTheme.colors
    val bg = if (isOnBrandSurface) Color.White.copy(alpha = 0.16f) else colors.cardSubtle
    val border = if (isOnBrandSurface) Color.White.copy(alpha = 0.25f) else colors.border
    val fg = if (isOnBrandSurface) Color.White else MaterialTheme.colorScheme.onSurface
    val sub = if (isOnBrandSurface) Color.White.copy(alpha = 0.78f) else colors.mutedForeground

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .clickable(enabled = attachment.available, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Description,
                contentDescription = null,
                tint = fg,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = attachment.name,
                    style = MaterialTheme.typography.labelMedium,
                    color = fg,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!attachment.available) {
                    Text(stringResource(R.string.starred_attachment_unavailable), style = ChatTypography.threadMeta, color = sub)
                } else if (attachment.size > 0) {
                    Text(
                        text = formatFileSize(attachment.size),
                        style = ChatTypography.threadMeta,
                        color = sub,
                    )
                }
            }
            if (attachment.available) {
                Icon(
                    imageVector = Icons.Outlined.Download,
                    contentDescription = stringResource(R.string.chats_attachment_download_cd, attachment.name),
                    tint = fg,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun FailedMessageBubble(
    failed: FailedOutgoingMessage,
    onRetry: () -> Unit,
    onDiscard: () -> Unit,
) {
    val colors = KoineTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("failed_msg_${failed.localId}"),
        horizontalAlignment = Alignment.End,
    ) {
        Surface(
            modifier = Modifier.widthIn(max = 320.dp),
            shape = RoundedCornerShape(
                topStart = 18.dp,
                topEnd = 18.dp,
                bottomStart = 18.dp,
                bottomEnd = 6.dp,
            ),
            color = colors.dangerSoft,
            border = BorderStroke(1.dp, colors.dangerBorder),
        ) {
            Column(
                modifier = Modifier.padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (failed.text.isNotBlank()) {
                    Text(
                        text = failed.text,
                        style = ChatTypography.messageBody,
                        color = colors.dangerInk,
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ErrorOutline,
                        contentDescription = null,
                        tint = colors.dangerInk,
                        modifier = Modifier.size(15.dp),
                    )
                    Text(
                        text = stringResource(R.string.chats_send_failed, failed.errorMessage),
                        style = ChatTypography.threadMeta,
                        color = colors.dangerInk,
                    )
                }
                Row(
                    modifier = Modifier.align(Alignment.End),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = onDiscard) {
                        Text(
                            text = stringResource(R.string.chats_discard),
                            color = colors.dangerInk,
                        )
                    }
                    Button(
                        onClick = onRetry,
                        modifier = Modifier.testTag("retry_btn_${failed.localId}"),
                        shape = RoundedCornerShape(10.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.danger,
                            contentColor = Color.White,
                        ),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.action_retry),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun GapSeparator() {
    val colors = KoineTheme.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 2.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = "··· ${stringResource(R.string.starred_gap_before)} ···",
            style = ChatTypography.threadMeta,
            color = colors.mutedForeground,
        )
    }
}

@Composable
private fun DaySeparator(date: LocalDate) {
    val colors = KoineTheme.colors
    val today = LocalDate.now()
    val label = when (date) {
        today -> stringResource(R.string.chats_day_today)
        today.minusDays(1) -> stringResource(R.string.chats_day_yesterday)
        else -> DAY_FORMATTER.format(date)
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
        ) {
            Text(
                text = label,
                style = ChatTypography.threadBadge,
                color = colors.mutedForeground,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
    }
}

private val TIME_FORMATTER: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")
private val DAY_FORMATTER: DateTimeFormatter = DateTimeFormatter.ofPattern("d MMM yyyy")

private fun parseLocalDate(iso: String): LocalDate? {
    if (iso.isBlank()) return null
    return runCatching {
        Instant.parse(iso).atZone(ZoneId.systemDefault()).toLocalDate()
    }.getOrNull()
}

private fun formatTimeOnly(iso: String): String {
    if (iso.isBlank()) return ""
    val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    return TIME_FORMATTER.format(instant.atZone(ZoneId.systemDefault()))
}

internal fun formatFileSize(bytes: Long): String {
    return when {
        bytes < 1024 -> "$bytes B"
        bytes < 1024 * 1024 -> "%.1f KB".format(bytes / 1024.0)
        else -> "%.1f MB".format(bytes / (1024.0 * 1024.0))
    }
}
