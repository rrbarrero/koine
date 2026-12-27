package dev.koine.android

import android.graphics.Color
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.ui.AppScreen
import dev.koine.android.ui.AppViewModel
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.components.KoineBrandMark
import dev.koine.android.ui.login.LoginScreen
import dev.koine.android.ui.theme.KoineTheme

class MainActivity : ComponentActivity() {

    private val viewModel: AppViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        setContent {
            val darkTheme = isSystemInDarkTheme()
            LaunchedEffect(darkTheme) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { darkTheme },
                    navigationBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { darkTheme },
                )
            }

            val lifecycleOwner = LocalLifecycleOwner.current
            DisposableEffect(lifecycleOwner) {
                val observer = LifecycleEventObserver { _, event ->
                    when (event) {
                        Lifecycle.Event.ON_START -> viewModel.onForegroundStart()
                        Lifecycle.Event.ON_STOP -> viewModel.onForegroundStop()
                        else -> Unit
                    }
                }
                lifecycleOwner.lifecycle.addObserver(observer)
                onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
            }

            val state by viewModel.uiState.collectAsStateWithLifecycle()
            val context = LocalContext.current

            LaunchedEffect(state.toastMessage) {
                val msg = state.toastMessage ?: return@LaunchedEffect
                Toast.makeText(context, msg, Toast.LENGTH_SHORT).show()
                viewModel.clearToast()
            }

            val filePickerLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.OpenDocument(),
            ) { uri ->
                val target = state.openChat ?: return@rememberLauncherForActivityResult
                if (uri != null) {
                    viewModel.addAttachmentFromUri(target, uri)
                }
            }

            KoineTheme(darkTheme = darkTheme) {
                when (state.screen) {
                    AppScreen.Splash -> {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .background(KoineTheme.colors.canvas),
                            contentAlignment = Alignment.Center,
                        ) {
                            KoineBrandMark(size = 64.dp)
                        }
                    }

                    AppScreen.Login -> {
                        LoginScreen(
                            state = state.loginState,
                            onServerUrlChange = viewModel::onServerUrlChange,
                            onUsernameChange = viewModel::onUsernameChange,
                            onPasswordChange = viewModel::onPasswordChange,
                            onTotpCodeChange = viewModel::onTotpCodeChange,
                            onSubmitCredentials = viewModel::submitCredentials,
                            onSubmitTotp = viewModel::submitTotp,
                            onBackToCredentials = viewModel::onBackToCredentials,
                        )
                    }

                    AppScreen.Main -> {
                        val openTarget = state.openChat
                        if (openTarget != null) {
                            BackHandler { viewModel.closeChat() }
                            val group = (openTarget as? ChatTarget.Group)?.let { gt ->
                                state.groups.find { it.id == gt.groupId }
                            }
                            val agentCard = (openTarget as? ChatTarget.Agent)?.let { at ->
                                state.cards[at.identity]
                            }
                            val title = when (openTarget) {
                                is ChatTarget.Group -> group?.displayName ?: openTarget.name
                                is ChatTarget.Agent -> agentCard?.displayName
                                    ?: openTarget.identity.substringAfter(':', openTarget.identity)
                            }
                            val isOnline = when (openTarget) {
                                is ChatTarget.Group -> group?.members?.any { m ->
                                    state.cards["${group.namespace}:$m"]?.online == true
                                } == true
                                is ChatTarget.Agent -> agentCard?.online == true
                            }
                            val subtitle = when (openTarget) {
                                is ChatTarget.Group -> {
                                    val total = group?.members?.size ?: 0
                                    val onlineCount = group?.members?.count { m ->
                                        state.cards["${group.namespace}:$m"]?.online == true
                                    } ?: 0
                                    stringResource(R.string.chats_group_members_online, onlineCount, total)
                                }
                                is ChatTarget.Agent -> {
                                    val machine = agentCard?.host?.takeIf { it.isNotBlank() }?.let {
                                        state.hostLabels[it] ?: it
                                    }
                                    val status = stringResource(
                                        if (isOnline) R.string.chats_agent_online else R.string.chats_agent_offline,
                                    )
                                    if (machine != null) "$status · $machine" else status
                                }
                            }

                            ChatThreadScreen(
                                target = openTarget,
                                title = title,
                                subtitle = subtitle,
                                isOnline = isOnline,
                                group = group,
                                cards = state.cards,
                                messages = state.threadMessages,
                                failedMessages = state.failedMessages[openTarget.key].orEmpty(),
                                attachmentsEnabled = state.threadAttachmentsEnabled,
                                draftText = state.drafts[openTarget.key].orEmpty(),
                                pendingAttachments = state.pendingAttachments[openTarget.key].orEmpty(),
                                isLoading = state.isLoadingThread,
                                isSending = state.isSendingMessage,
                                errorMessage = state.threadErrorMessage,
                                onBack = viewModel::closeChat,
                                onRefresh = viewModel::refreshOpenChat,
                                onDraftChange = { viewModel.onDraftChange(openTarget, it) },
                                onPickAttachment = { filePickerLauncher.launch(arrayOf("*/*")) },
                                onRemoveAttachment = { viewModel.removePendingAttachment(openTarget, it) },
                                onSend = viewModel::sendCurrentMessage,
                                onRetryFailed = viewModel::retryFailedMessage,
                                onDiscardFailed = { viewModel.discardFailedMessage(openTarget, it) },
                                onDownloadAttachment = viewModel::downloadAttachment,
                            )
                        } else {
                            MainShell(
                                username = state.session?.username.orEmpty(),
                                connectionIndicator = state.connectionIndicator,
                                selectedTab = state.selectedTab,
                                approvals = state.approvals,
                                cards = state.cards,
                                hostLabels = state.hostLabels,
                                isLoadingApprovals = state.isLoadingApprovals,
                                decidingIds = state.decidingIds,
                                errorMessage = state.errorMessage,
                                agentSummaries = state.agentSummaries,
                                groupSummaries = state.groupSummaries,
                                groups = state.groups,
                                adminAgents = state.adminAgents,
                                isLoadingChats = state.isLoadingChats,
                                onSelectTab = viewModel::selectTab,
                                onRefreshApprovals = viewModel::refreshApprovals,
                                onApprove = viewModel::approve,
                                onDeny = viewModel::deny,
                                onDismissError = viewModel::dismissError,
                                onRefreshChats = viewModel::refreshChatsList,
                                onRefreshAgents = viewModel::refreshAdminAgents,
                                onOpenChat = viewModel::openChat,
                                onLogout = viewModel::logout,
                            )
                        }
                    }
                }
            }
        }
    }
}
