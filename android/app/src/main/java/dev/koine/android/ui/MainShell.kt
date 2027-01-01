package dev.koine.android.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Logout
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.ui.agents.AgentsScreen
import dev.koine.android.ui.approvals.ApprovalsScreen
import dev.koine.android.ui.chats.ChatsListScreen
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.components.KoineBrandMark
import dev.koine.android.ui.frequent.FrequentNoticeBar
import dev.koine.android.ui.theme.KoineTheme

enum class MainTab {
    Approvals,
    Chats,
    Agents,
}

@Composable
fun MainShell(
    username: String,
    connectionIndicator: ConnectionIndicator,
    selectedTab: MainTab,
    approvals: List<ApprovalItem>,
    cards: Map<String, AgentCard>,
    hostLabels: Map<String, String>,
    isLoadingApprovals: Boolean,
    decidingIds: Set<String>,
    errorMessage: String?,
    agentSummaries: List<AgentConversationSummary> = emptyList(),
    groupSummaries: List<GroupConversationSummary> = emptyList(),
    groups: List<GroupInfo> = emptyList(),
    adminAgents: List<AdminAgentRecord> = emptyList(),
    favorites: Set<String> = emptySet(),
    favoritesSupported: Boolean = false,
    isLoadingChats: Boolean = false,
    showOfflineAgents: Boolean = true,
    proposalsSupported: Boolean = false,
    openProposalsCount: Int = 0,
    normsToConfirm: Int = 0,
    rolesByAgent: Map<String, RoleRecord> = emptyMap(),
    savingRoleAgentIds: Set<String> = emptySet(),
    roleSaveErrorMessage: String? = null,
    waitingAlerts: List<WaitingAlert> = emptyList(),
    waitingSupported: Boolean = false,
    unansweredConfirmations: List<UnansweredConfirmation> = emptyList(),
    retryingUnansweredIds: Set<String> = emptySet(),
    dismissingUnansweredIds: Set<String> = emptySet(),
    unansweredErrorMessage: String? = null,
    focusUnansweredSection: Boolean = false,
    onConsumedFocusUnanswered: () -> Unit = {},
    onDismissUnansweredError: () -> Unit = {},
    onRetryUnanswered: (UnansweredConfirmation) -> Unit = {},
    onDismissUnanswered: (UnansweredConfirmation) -> Unit = {},
    onSelectTab: (MainTab) -> Unit,
    onRefreshApprovals: () -> Unit,
    onApprove: (ApprovalItem) -> Unit,
    onReviewApproval: (ApprovalItem) -> Unit = {},
    onDeny: (ApprovalItem, String?) -> Unit,
    onDismissError: () -> Unit,
    onRefreshChats: () -> Unit = {},
    onRefreshAgents: () -> Unit = {},
    onOpenRecord: () -> Unit = {},
    onOpenChat: (ChatTarget) -> Unit = {},
    onToggleFavorite: (ChatTarget) -> Unit = {},
    onCreateGroup: () -> Unit = {},
    onOpenStarred: () -> Unit = {},
    onOpenQuotas: () -> Unit = {},
    onOpenSessions: () -> Unit = {},
    onOpenProposals: () -> Unit = {},
    onSaveRole: (agentId: String, role: String, notify: Boolean, onSuccess: () -> Unit) -> Unit = { _, _, _, _ -> },
    onClearRoleSaveError: () -> Unit = {},
    onOpenSettings: () -> Unit = {},
    onOpenDevices: () -> Unit = {},
    onOpenFiles: () -> Unit = {},
    onLogout: () -> Unit,
) {
    val colors = KoineTheme.colors
    var showAccountMenu by remember { mutableStateOf(false) }

    Scaffold(
        containerColor = colors.canvas,
        topBar = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.card)
                    .statusBarsPadding(),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        KoineBrandMark(
                            size = 38.dp,
                            connectionIndicator = connectionIndicator,
                        )
                        Column {
                            Text(
                                text = stringResource(R.string.app_name),
                                style = MaterialTheme.typography.titleLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            val statusText = when (connectionIndicator) {
                                ConnectionIndicator.Live -> stringResource(R.string.status_live)
                                ConnectionIndicator.Reconnecting -> stringResource(R.string.status_reconnecting)
                                ConnectionIndicator.Offline -> stringResource(R.string.status_offline)
                            }
                            val statusColor = when (connectionIndicator) {
                                ConnectionIndicator.Live -> colors.online
                                ConnectionIndicator.Reconnecting -> colors.amberInk
                                ConnectionIndicator.Offline -> colors.mutedForeground
                            }
                            Text(
                                text = statusText,
                                style = MaterialTheme.typography.labelSmall,
                                color = statusColor,
                            )
                        }
                    }

                    Box {
                        val initial = username.trim().firstOrNull()?.uppercaseChar()?.toString() ?: "K"
                        IconButton(onClick = { showAccountMenu = true }) {
                            Box(
                                modifier = Modifier
                                    .size(36.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.onSurface),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = initial,
                                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Bold),
                                    color = MaterialTheme.colorScheme.surface,
                                )
                            }
                        }

                        DropdownMenu(
                            expanded = showAccountMenu,
                            onDismissRequest = { showAccountMenu = false },
                        ) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = stringResource(R.string.account_signed_in_as, username),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.mutedForeground,
                                    )
                                },
                                onClick = {},
                                enabled = false,
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.account_devices)) },
                                leadingIcon = {
                                    Icon(
                                        imageVector = Icons.Outlined.Smartphone,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                onClick = {
                                    showAccountMenu = false
                                    onOpenDevices()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.files_title)) },
                                leadingIcon = {
                                    Icon(
                                        imageVector = Icons.Outlined.Folder,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                onClick = {
                                    showAccountMenu = false
                                    onOpenFiles()
                                },
                                modifier = Modifier.testTag("account_files"),
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.account_settings)) },
                                leadingIcon = {
                                    Icon(
                                        imageVector = Icons.Outlined.Settings,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                onClick = {
                                    showAccountMenu = false
                                    onOpenSettings()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.account_logout)) },
                                leadingIcon = {
                                    Icon(
                                        imageVector = Icons.AutoMirrored.Outlined.Logout,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                onClick = {
                                    showAccountMenu = false
                                    onLogout()
                                },
                            )
                        }
                    }
                }

                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(1.dp)
                        .background(colors.border),
                )
            }
        },
        bottomBar = {
            Column {
                FrequentNoticeBar(Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(1.dp)
                        .background(colors.border),
                )
                NavigationBar(
                    containerColor = colors.card,
                    tonalElevation = 0.dp,
                ) {
                    val navItemColors = NavigationBarItemDefaults.colors(
                        selectedIconColor = colors.brandInk,
                        selectedTextColor = colors.brandInk,
                        indicatorColor = colors.brandSoft,
                        unselectedIconColor = colors.mutedForeground,
                        unselectedTextColor = colors.mutedForeground,
                    )

                    val pendingCount = approvals.size + waitingAlerts.count { it.calls } + unansweredConfirmations.size
                    val badgeCd = if (pendingCount > 0) {
                        stringResource(R.string.nav_approvals_badge_cd, pendingCount)
                    } else {
                        null
                    }

                    NavigationBarItem(
                        selected = selectedTab == MainTab.Approvals,
                        onClick = { onSelectTab(MainTab.Approvals) },
                        colors = navItemColors,
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (pendingCount > 0) {
                                        Badge(
                                            containerColor = colors.amber,
                                            contentColor = androidx.compose.ui.graphics.Color(0xFF451A03),
                                            modifier = Modifier.semantics {
                                                if (badgeCd != null) contentDescription = badgeCd
                                            },
                                        ) {
                                            Text(
                                                text = if (pendingCount > 99) "99+" else pendingCount.toString(),
                                                style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                                            )
                                        }
                                    }
                                },
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.VerifiedUser,
                                    contentDescription = stringResource(R.string.nav_approvals),
                                )
                            }
                        },
                        label = { Text(stringResource(R.string.nav_approvals)) },
                    )

                    NavigationBarItem(
                        selected = selectedTab == MainTab.Chats,
                        onClick = { onSelectTab(MainTab.Chats) },
                        colors = navItemColors,
                        icon = {
                            Icon(
                                imageVector = Icons.Outlined.ChatBubbleOutline,
                                contentDescription = stringResource(R.string.nav_chats),
                            )
                        },
                        label = { Text(stringResource(R.string.nav_chats)) },
                    )

                    NavigationBarItem(
                        selected = selectedTab == MainTab.Agents,
                        onClick = { onSelectTab(MainTab.Agents) },
                        colors = navItemColors,
                        icon = {
                            Icon(
                                imageVector = Icons.Outlined.Devices,
                                contentDescription = stringResource(R.string.nav_agents),
                            )
                        },
                        label = { Text(stringResource(R.string.nav_agents)) },
                    )
                }
            }
        },
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            when (selectedTab) {
                MainTab.Approvals -> ApprovalsScreen(
                    approvals = approvals,
                    cards = cards,
                    hostLabels = hostLabels,
                    isLoading = isLoadingApprovals,
                    decidingIds = decidingIds,
                    errorMessage = errorMessage,
                    onRefresh = onRefreshApprovals,
                    onApprove = onApprove,
                    onReview = onReviewApproval,
                    onDeny = onDeny,
                    onDismissError = onDismissError,
                    waitingAlerts = waitingAlerts,
                    unansweredConfirmations = unansweredConfirmations,
                    retryingUnansweredIds = retryingUnansweredIds,
                    dismissingUnansweredIds = dismissingUnansweredIds,
                    unansweredErrorMessage = unansweredErrorMessage,
                    focusUnansweredSection = focusUnansweredSection,
                    onConsumedFocusUnanswered = onConsumedFocusUnanswered,
                    onDismissUnansweredError = onDismissUnansweredError,
                    onRetryUnanswered = onRetryUnanswered,
                    onDismissUnanswered = onDismissUnanswered,
                    onOpenChat = onOpenChat,
                    onOpenRecord = onOpenRecord,
                )
                MainTab.Chats -> ChatsListScreen(
                    agentSummaries = agentSummaries,
                    groupSummaries = groupSummaries,
                    groups = groups,
                    cards = cards,
                    hostLabels = hostLabels,
                    approvals = approvals,
                    favorites = favorites,
                    favoritesSupported = favoritesSupported,
                    isLoading = isLoadingChats,
                    onRefresh = onRefreshChats,
                    onOpenChat = onOpenChat,
                    onOpenApprovals = { onSelectTab(MainTab.Approvals) },
                    onToggleFavorite = onToggleFavorite,
                    onCreateGroup = onCreateGroup,
                    onOpenStarred = onOpenStarred,
                    showOfflineAgents = showOfflineAgents,
                    onOpenSettings = onOpenSettings,
                )
                MainTab.Agents -> AgentsScreen(
                    cards = cards,
                    adminAgents = adminAgents,
                    hostLabels = hostLabels,
                    approvals = approvals,
                    waitingAlerts = waitingAlerts,
                    waitingSupported = waitingSupported,
                    onRefresh = onRefreshAgents,
                    onOpenChat = onOpenChat,
                    onOpenApprovals = { onSelectTab(MainTab.Approvals) },
                    onOpenQuotas = onOpenQuotas,
                    onOpenSessions = onOpenSessions,
                    proposalsSupported = proposalsSupported,
                    openProposalsCount = openProposalsCount,
                    normsToConfirm = normsToConfirm,
                    rolesByAgent = rolesByAgent,
                    savingRoleAgentIds = savingRoleAgentIds,
                    roleSaveErrorMessage = roleSaveErrorMessage,
                    onOpenProposals = onOpenProposals,
                    onSaveRole = onSaveRole,
                    onClearRoleSaveError = onClearRoleSaveError,
                    showOfflineAgents = showOfflineAgents,
                    onOpenSettings = onOpenSettings,
                )
            }
        }
    }
}

@Composable
private fun MilestonePlaceholder(
    title: String,
    body: String,
) {
    val colors = KoineTheme.colors
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.canvas)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Spacer(Modifier.height(2.dp))
                Text(
                    text = body,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.mutedForeground,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}
