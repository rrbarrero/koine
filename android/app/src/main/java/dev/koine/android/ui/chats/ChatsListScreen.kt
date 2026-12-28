package dev.koine.android.ui.chats

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.GroupAdd
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

data class ChatListRow(
    val target: ChatTarget,
    val title: String,
    val subtitle: String,
    val badgeTag: String?,
    val isGroup: Boolean,
    val isOnline: Boolean,
    val unreadCount: Int,
    val lastAt: String,
    val groupOnlineMembers: Int = 0,
    val groupTotalMembers: Int = 0,
    val mentionsOnly: Boolean = false,
)

@Composable
fun ChatsListScreen(
    agentSummaries: List<AgentConversationSummary>,
    groupSummaries: List<GroupConversationSummary>,
    groups: List<GroupInfo>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    isLoading: Boolean,
    onRefresh: () -> Unit,
    onOpenChat: (ChatTarget) -> Unit,
    onCreateGroup: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    var query by rememberSaveable { mutableStateOf("") }

    val groupMembersFmt = stringResource(R.string.chats_group_members_online, 0, 0)
    val rows = remember(agentSummaries, groupSummaries, groups, cards, hostLabels, groupMembersFmt) {
        buildChatRows(agentSummaries, groupSummaries, groups, cards, hostLabels)
    }

    val filtered = remember(rows, query) {
        val q = query.trim().lowercase()
        if (q.isEmpty()) {
            rows
        } else {
            rows.filter {
                it.title.lowercase().contains(q) ||
                    it.subtitle.lowercase().contains(q) ||
                    (it.badgeTag?.lowercase()?.contains(q) == true)
            }
        }
    }

    val groupRows = remember(filtered) { filtered.filter { it.isGroup } }
    val agentRows = remember(filtered) { filtered.filterNot { it.isGroup } }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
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

        if (isLoading && rows.isEmpty()) {
            items(4, key = { "chat_skeleton_$it" }) {
                ChatRowSkeleton()
            }
        } else if (filtered.isEmpty()) {
            item(key = "chats_empty") {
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
                            text = stringResource(R.string.chats_empty_title),
                            style = MaterialTheme.typography.titleLarge,
                        )
                        Text(
                            text = stringResource(R.string.chats_empty_body),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.mutedForeground,
                            textAlign = TextAlign.Center,
                        )
                    }
                }
            }
        } else {
            if (groupRows.isNotEmpty()) {
                item(key = "section_groups") {
                    SectionLabel(stringResource(R.string.chats_section_groups))
                }
                items(groupRows, key = { it.target.key }) { row ->
                    ChatRowCard(row = row, onClick = { onOpenChat(row.target) })
                }
            }

            if (agentRows.isNotEmpty()) {
                item(key = "section_agents") {
                    SectionLabel(stringResource(R.string.chats_section_agents))
                }
                items(agentRows, key = { it.target.key }) { row ->
                    ChatRowCard(row = row, onClick = { onOpenChat(row.target) })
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

@Composable
private fun ChatRowCard(
    row: ChatListRow,
    onClick: () -> Unit,
) {
    val colors = KoineTheme.colors
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .testTag("chat_row_${row.target.key}"),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(
            width = 1.dp,
            color = if (row.unreadCount > 0) colors.amberBorder else colors.border,
        ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // Avatar with live dot
            Box(modifier = Modifier.size(44.dp)) {
                Box(
                    modifier = Modifier
                        .matchParentSize()
                        .clip(RoundedCornerShape(14.dp))
                        .background(if (row.isGroup) colors.brandSoft else colors.cardSubtle)
                        .border(1.dp, colors.border, RoundedCornerShape(14.dp)),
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
                        Text(
                            text = row.title.firstOrNull()?.uppercaseChar()?.toString() ?: "A",
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .size(12.dp)
                        .clip(CircleShape)
                        .background(if (row.isOnline) colors.online else colors.mutedForeground.copy(alpha = 0.5f))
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
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    val resolvedTag = if (row.isGroup && row.mentionsOnly) {
                        stringResource(R.string.chats_mentions_only_badge)
                    } else {
                        row.badgeTag
                    }
                    if (!resolvedTag.isNullOrBlank()) {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = colors.brandSoft,
                        ) {
                            Text(
                                text = resolvedTag,
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.brandInk,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
                val subtitleText = if (row.isGroup && row.groupTotalMembers > 0) {
                    stringResource(
                        R.string.chats_group_members_online,
                        row.groupOnlineMembers,
                        row.groupTotalMembers,
                    )
                } else {
                    row.subtitle
                }
                Text(
                    text = subtitleText,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            Column(
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val timeLabel = formatShortTimestamp(row.lastAt)
                if (timeLabel.isNotEmpty()) {
                    Text(
                        text = timeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.mutedForeground,
                    )
                }
                if (row.unreadCount > 0) {
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = colors.amber,
                    ) {
                        Text(
                            text = if (row.unreadCount > 99) "99+" else row.unreadCount.toString(),
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                            color = Color(0xFF451A03),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                }
            }
        }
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

internal fun buildChatRows(
    agentSummaries: List<AgentConversationSummary>,
    groupSummaries: List<GroupConversationSummary>,
    groups: List<GroupInfo>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
): List<ChatListRow> {
    val groupActivityById = groupSummaries.associateBy { it.groupId }
    val groupRows = groups.map { g ->
        val summary = groupActivityById[g.id] ?: groupActivityById["${g.namespace}:${g.name}"]
        val onlineMembers = g.members.count { memberId ->
            cards["${g.namespace}:$memberId"]?.online == true
        }
        ChatListRow(
            target = ChatTarget.Group(groupId = g.id, namespace = g.namespace, name = g.name),
            title = g.displayName,
            subtitle = "${g.members.size} members · $onlineMembers online",
            badgeTag = null,
            isGroup = true,
            isOnline = onlineMembers > 0,
            unreadCount = summary?.unread ?: 0,
            lastAt = summary?.lastAt.orEmpty(),
            groupOnlineMembers = onlineMembers,
            groupTotalMembers = g.members.size,
            mentionsOnly = g.mentionsChoose,
        )
    }.sortedWith(compareByDescending<ChatListRow> { it.unreadCount > 0 }.thenByDescending { it.lastAt }.thenBy { it.title })

    val summaryByPeer = agentSummaries.associateBy { it.peer }
    val allAgentIds = (summaryByPeer.keys + cards.keys).distinct()
    val agentRows = allAgentIds.mapNotNull { identity ->
        val card = cards[identity]
        if (card != null && !ChatLogic.isChatCapableAgent(card.kind)) return@mapNotNull null
        val summary = summaryByPeer[identity]
        val title = card?.displayName ?: identity.substringAfter(':', identity)
        val machine = card?.host?.takeIf { it.isNotBlank() }?.let { hostLabels[it] ?: it }
        ChatListRow(
            target = ChatTarget.Agent(identity),
            title = title,
            subtitle = machine ?: identity.substringBefore(':', "default"),
            badgeTag = card?.kind,
            isGroup = false,
            isOnline = card?.online == true,
            unreadCount = summary?.unread ?: 0,
            lastAt = summary?.lastAt.orEmpty(),
        )
    }.sortedWith(
        compareByDescending<ChatListRow> { it.unreadCount > 0 }
            .thenByDescending { it.lastAt }
            .thenByDescending { it.isOnline }
            .thenBy { it.title.lowercase() },
    )

    return groupRows + agentRows
}

internal fun formatShortTimestamp(iso: String): String {
    if (iso.isBlank()) return ""
    val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    val zone = ZoneId.systemDefault()
    val local = instant.atZone(zone)
    val now = Instant.now().atZone(zone)
    return if (local.toLocalDate() == now.toLocalDate()) {
        DateTimeFormatter.ofPattern("HH:mm").format(local)
    } else {
        DateTimeFormatter.ofPattern("d MMM").format(local)
    }
}
