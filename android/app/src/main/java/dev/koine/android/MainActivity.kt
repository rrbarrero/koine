package dev.koine.android

import android.Manifest
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.widget.Toast
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import kotlinx.coroutines.delay
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.koine.android.data.launch.AgentTerminalLogic
import dev.koine.android.data.launch.SessionPrefill
import dev.koine.android.data.launch.SpotTarget
import dev.koine.android.ui.approvals.LocalManagementActions
import dev.koine.android.ui.approvals.ManagementActions
import dev.koine.android.ui.files.DeleteFilesDialog
import dev.koine.android.ui.files.FilesActions
import dev.koine.android.ui.files.FilesScreen
import dev.koine.android.ui.files.LocalDeleteFiles
import dev.koine.android.ui.groups.GroupOpenActions
import dev.koine.android.ui.groups.GroupOpenScreen
import dev.koine.android.data.launch.SleepLogic
import dev.koine.android.ui.components.LocalPictures
import dev.koine.android.ui.pictures.PictureDialog
import dev.koine.android.ui.wake.LocalWakeActions
import dev.koine.android.ui.wake.WakeActions
import dev.koine.android.ui.wake.presenceWord
import dev.koine.android.ui.frequent.FrequentActions
import dev.koine.android.ui.frequent.LocalFrequentActions
import dev.koine.android.ui.record.RecordActions
import dev.koine.android.ui.record.RecordScreen
import dev.koine.android.data.launch.TerminalAvailability
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.waiting.WaitingLogic
import dev.koine.android.ui.AppScreen
import dev.koine.android.ui.AppViewModel
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.agents.QuotasScreen
import dev.koine.android.ui.agents.SessionsScreen
import dev.koine.android.ui.approvals.ApprovalReviewScreen
import dev.koine.android.ui.chats.AgentDetailSheet
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.chats.CreateGroupScreen
import dev.koine.android.ui.chats.GroupDetailSheet
import dev.koine.android.ui.chats.StarredMessagesScreen
import dev.koine.android.ui.components.KoineBrandMark
import dev.koine.android.ui.components.LocalWaitingActions
import dev.koine.android.ui.components.WaitingActions
import dev.koine.android.ui.devices.BiometricEnrollmentOfferDialog
import dev.koine.android.ui.devices.DevicesScreen
import dev.koine.android.ui.login.LoginScreen
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.ui.norms.LocalNormActions
import dev.koine.android.ui.norms.NormActions
import dev.koine.android.ui.norms.NormEditorDialog
import dev.koine.android.ui.proposals.ProposalsScreen
import dev.koine.android.ui.settings.SettingsScreen
import dev.koine.android.ui.terminal.TerminalScreen
import dev.koine.android.ui.theme.KoineTheme

class MainActivity : FragmentActivity() {

    private val viewModel: AppViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handleNotificationIntent(intent)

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
            dev.koine.android.ui.speech.SpeechNotice()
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

            val notifPermissionLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.RequestPermission(),
            ) { granted ->
                if (granted) {
                    viewModel.syncFcmTokenIfEnrolled()
                }
            }

            LaunchedEffect(state.requestNotificationPermission) {
                if (state.requestNotificationPermission) {
                    viewModel.clearNotificationPermissionRequest()
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        !KoineNotificationHelper.hasNotificationPermission(context)
                    ) {
                        notifPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                    }
                }
            }

            val strongBiometricAvailable = BiometricManager.from(context)
                .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
                BiometricManager.BIOMETRIC_SUCCESS

            KoineTheme(darkTheme = darkTheme) {
                val openOutside: (String) -> Unit = { url ->
                    if (runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }.isFailure) {
                        Toast.makeText(context, context.getString(R.string.agent_detail_console_open_failed), Toast.LENGTH_SHORT).show()
                    }
                }
                val openPanelTerminal: (String, String) -> Unit = { launcherId, sessionName ->
                    val url = AgentTerminalLogic.buildTerminalUrl(
                        serverUrl = state.session?.serverUrl.orEmpty(),
                        launcherId = launcherId,
                        sessionName = sessionName,
                    )
                    viewModel.openTerminal(url)
                }
                val waitingActions = WaitingActions(
                    onHide = viewModel::hideWaiting,
                    onCloseSession = viewModel::closeStoppedSession,
                    terminalOf = { alert ->
                        WaitingLogic.terminalOf(alert, state.cards, state.adminAgents, state.launchers)
                            ?.let { (launcher, name) -> { openPanelTerminal(launcher, name) } }
                    },
                    busyIds = state.busyWaitingIds,
                )
                val normActions = NormActions(
                    overview = state.norms,
                    busy = state.normBusy,
                    notice = state.normNotice,
                    groupsFor = { m -> if (state.norms == null) emptyList() else NormLogic.groupsFor(m, state.groups) },
                    onOpen = viewModel::openNorm,
                    onChange = viewModel::changeNorms,
                    onDismissNotice = viewModel::dismissNormNotice,
                )
                LaunchedEffect(state.frequent.target) {
                    val target = state.frequent.target ?: return@LaunchedEffect
                    viewModel.frequent.targetReached()
                    when (target) {
                        is SpotTarget.Terminal -> openPanelTerminal(target.launcher, target.session)
                        is SpotTarget.Chat -> viewModel.openChat(ChatTarget.Agent(target.agent))
                    }
                }
                val managementActions = ManagementActions(
                    state = state.management,
                    approvals = state.approvals,
                    unseen = state.unseen,
                    onSet = viewModel.management::set,
                    onRetry = viewModel.management::load,
                    onOpen = viewModel::openManagement,
                    onLeaveUnseen = viewModel.management::leaveUnseen,
                )
                val frequentActions = FrequentActions(
                    state = state.frequent,
                    onTap = viewModel.frequent::tap,
                    onFirstMessage = { viewModel.openSessions(SessionPrefill(it.launcher, it.client, it.project)) },
                    onPin = { spot, on -> viewModel.frequent.change(spot, pinned = on) },
                    onRemove = { viewModel.frequent.change(it, hidden = true) },
                    onClose = viewModel.frequent::close,
                    onDismissNotice = viewModel.frequent::dismissNotice,
                )
                // One falls asleep with nothing else happening.
                var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
                LaunchedEffect(state.cards, state.launchers) {
                    while (true) {
                        now = System.currentTimeMillis()
                        delay(15_000)
                    }
                }
                val wakeActions = WakeActions(
                    sleeping = { SleepLogic.sleeping(state.cards[it], state.launchers, now) },
                    waking = state.waking,
                    onWake = viewModel.waker::wake,
                )
                CompositionLocalProvider(
                    LocalPictures provides state.pictures.pictures,
                    LocalWakeActions provides wakeActions,
                    LocalFrequentActions provides frequentActions,
                    LocalManagementActions provides managementActions,
                    LocalDeleteFiles provides viewModel.files::askFor,
                    LocalWaitingActions provides waitingActions,
                    LocalNormActions provides normActions,
                ) {
                state.pictures.choosing?.let { agent ->
                    PictureDialog(
                        state = state.pictures,
                        name = state.cards[agent]?.displayName ?: agent.substringAfter(':'),
                        onSave = viewModel.pictures::save,
                        onCancel = viewModel.pictures::cancel,
                    )
                }
                DeleteFilesDialog(state.files.asking, onDelete = viewModel.files::delete, onCancel = viewModel.files::cancel)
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

                    AppScreen.OfflineRetry -> {
                        val colors = KoineTheme.colors
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .background(colors.canvas)
                                .padding(24.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                KoineBrandMark(size = 56.dp)
                                Spacer(Modifier.height(4.dp))
                                Text(
                                    text = stringResource(R.string.restore_offline_title),
                                    style = MaterialTheme.typography.titleLarge,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    textAlign = TextAlign.Center,
                                )
                                Text(
                                    text = state.restoreErrorMessage
                                        ?: stringResource(R.string.restore_offline_body),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.mutedForeground,
                                    textAlign = TextAlign.Center,
                                )
                                Spacer(Modifier.height(8.dp))
                                Button(
                                    onClick = viewModel::retryRestoreSession,
                                    enabled = !state.isRetryingRestore,
                                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                                ) {
                                    if (state.isRetryingRestore) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(18.dp),
                                            strokeWidth = 2.dp,
                                            color = MaterialTheme.colorScheme.onPrimary,
                                        )
                                    } else {
                                        Text(stringResource(R.string.action_retry))
                                    }
                                }
                                TextButton(onClick = viewModel::signInWithAnotherAccount) {
                                    Text(stringResource(R.string.restore_sign_in_other))
                                }
                            }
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
                            onBiometricSignIn = { launchBiometricUnlock() },
                        )
                    }

                    AppScreen.Main -> {
                        val reviewed = state.openApprovalId?.let { id -> state.approvals.find { it.id == id } }
                        if (reviewed != null) {
                            BackHandler { viewModel.closeApproval() }
                            val card = state.cards[reviewed.agent]
                            ApprovalReviewScreen(
                                item = reviewed,
                                agentName = card?.displayName ?: reviewed.agent.substringAfter(':', reviewed.agent),
                                machineLabel = card?.host?.let { state.hostLabels[it]?.ifBlank { null } ?: it },
                                choices = state.approvalChoices[reviewed.id].orEmpty(),
                                isDeciding = reviewed.id in state.decidingIds,
                                errorMessage = state.errorMessage,
                                onBack = viewModel::closeApproval,
                                onApprove = { viewModel.approveReviewed(reviewed) },
                                onDeny = { viewModel.deny(reviewed, it) },
                                onToggleOption = { q, label -> viewModel.toggleApprovalOption(reviewed, q, label) },
                                onWriteAnswer = { q, text -> viewModel.writeApprovalAnswer(reviewed, q, text) },
                            )
                        } else if (state.showDevicesScreen) {
                            BackHandler { viewModel.closeDevices() }
                            DevicesScreen(
                                devices = state.devices,
                                pushAvailable = state.pushAvailable,
                                isLoading = state.isLoadingDevices,
                                revokingIds = state.revokingDeviceIds,
                                onBack = viewModel::closeDevices,
                                onRefresh = viewModel::refreshDevices,
                                onRevoke = viewModel::revokeDevice,
                            )
                        } else if (state.showSettingsScreen) {
                            BackHandler { viewModel.closeSettings() }
                            SettingsScreen(
                                showOfflineAgents = state.showOfflineAgents,
                                readAloudSpeed = state.readAloudSpeed,
                                onToggleShowOfflineAgents = viewModel::setShowOfflineAgents,
                                onSelectReadAloudSpeed = viewModel::setReadAloudSpeed,
                                onBack = viewModel::closeSettings,
                            )
                        } else if (state.showQuotasScreen) {
                            BackHandler { viewModel.closeQuotas() }
                            QuotasScreen(
                                cards = state.cards,
                                adminAgents = state.adminAgents,
                                hostLabels = state.hostLabels,
                                onBack = viewModel::closeQuotas,
                                onRefresh = viewModel::refreshAdminAgents,
                                approvals = state.approvals,
                                showOfflineAgents = state.showOfflineAgents,
                                onOpenSettings = viewModel::openSettings,
                            )
                        } else if (state.showSessionsScreen) {
                            BackHandler { viewModel.closeSessions() }
                            SessionsScreen(
                                launchers = state.launchers,
                                hostLabels = state.hostLabels,
                                isLoading = state.isLoadingLaunchers,
                                isSubmitting = state.isSubmittingSession,
                                errorMessage = state.sessionsErrorMessage,
                                openStatus = state.sessionOpenStatus,
                                onBack = viewModel::closeSessions,
                                onRefresh = viewModel::refreshLaunchers,
                                onStartSession = viewModel::startLauncherSession,
                                onOpenChat = viewModel::openChatFromSessions,
                                onDismissStatus = viewModel::dismissSessionOpenStatus,
                                prefill = state.sessionPrefill,
                                onOpenTerminal = openPanelTerminal,
                            )
                        } else if (state.files.open) {
                            BackHandler { viewModel.files.close() }
                            FilesScreen(
                                state = state.files,
                                cards = state.cards,
                                actions = FilesActions(
                                    onBack = viewModel.files::close,
                                    onRefresh = viewModel.files::load,
                                    onAgent = viewModel.files::show,
                                    onAsk = viewModel.files::ask,
                                ),
                            )
                        } else if (state.groupOpen.open) {
                            BackHandler { viewModel.groupOpen.close() }
                            GroupOpenScreen(
                                state = state.groupOpen,
                                cards = state.cards,
                                hostLabels = state.hostLabels,
                                actions = GroupOpenActions(
                                    onBack = viewModel.groupOpen::close,
                                    onRefresh = viewModel.groupOpen::load,
                                    onChoose = viewModel.groupOpen::choose,
                                    onWrite = viewModel.groupOpen::write,
                                    onSend = viewModel.groupOpen::send,
                                ),
                            )
                        } else if (state.record.open) {
                            BackHandler { viewModel.record.reset() }
                            RecordScreen(
                                state = state.record,
                                cards = state.cards,
                                hostLabels = state.hostLabels,
                                actions = RecordActions(
                                    onBack = viewModel.record::reset,
                                    onRefresh = viewModel.record::load,
                                    onFilter = viewModel.record::show,
                                    onClear = viewModel.record::clearAll,
                                    onDone = viewModel.record::done,
                                    onUndo = viewModel.record::undo,
                                    onDismissNotice = viewModel.record::dismissNotice,
                                    onRemoveReader = viewModel.record::removeReader,
                                    onPrepareSend = viewModel.record::prepare,
                                    onSend = viewModel.record::send,
                                    onCancelSend = viewModel.record::cancelSend,
                                ),
                            )
                        } else if (state.showProposalsScreen) {
                            BackHandler { viewModel.closeProposals() }
                            ProposalsScreen(
                                overview = state.proposalsOverview,
                                cards = state.cards,
                                groups = state.groups,
                                isLoading = state.isLoadingProposals,
                                loadErrorMessage = state.proposalsErrorMessage,
                                actionErrorMessage = state.proposalActionErrorMessage,
                                decidingIds = state.decidingProposalIds,
                                onRefresh = viewModel::refreshProposals,
                                onDismissActionError = viewModel::dismissProposalActionError,
                                onApprove = viewModel::approveProposal,
                                onReject = viewModel::rejectProposal,
                                onBack = viewModel::closeProposals,
                            )
                        } else if (state.showStarredScreen) {
                            BackHandler { viewModel.closeStarredMessages() }
                            StarredMessagesScreen(
                                messages = state.starredMessages,
                                limit = state.starredLimit,
                                filterChat = state.starredFilterChat,
                                cards = state.cards,
                                groups = state.groups,
                                isLoading = state.isLoadingStarred,
                                errorMessage = state.starredErrorMessage,
                                onSelectFilter = viewModel::selectStarredFilter,
                                onOpenMessage = viewModel::openStarredMessageInChat,
                                onUnstarMessage = viewModel::toggleStarMessage,
                                onRefresh = viewModel::refreshStarredMessages,
                                onBack = viewModel::closeStarredMessages,
                                onWholeText = viewModel::wholeMessageText,
                            )
                        } else if (state.showCreateGroupScreen) {
                            BackHandler { viewModel.closeCreateGroup() }
                            CreateGroupScreen(
                                namespaces = state.namespaces,
                                cards = state.cards,
                                adminAgents = state.adminAgents,
                                hostLabels = state.hostLabels,
                                createState = state.createGroupState,
                                draft = state.createGroupDraft,
                                onDraftChange = viewModel::updateCreateGroupDraft,
                                onBack = viewModel::closeCreateGroup,
                                onCreate = viewModel::createGroup,
                                onRetryFailedMembers = viewModel::retryFailedGroupMembers,
                                onOpenCreatedGroup = viewModel::openCreatedGroup,
                            )
                        } else {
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
                                        val status = presenceWord(openTarget.identity, isOnline)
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
                                    onOpenGroupDetail = viewModel::openGroupDetail,
                                    onOpenAgentDetail = viewModel::openAgentDetail,
                                    favoritesSupported = state.favoritesSupported,
                                    isFavorite = openTarget.key in state.favorites,
                                    onToggleFavorite = { viewModel.toggleFavorite(openTarget) },
                                    isHistoryView = state.threadIsHistoryView,
                                    moreBefore = state.threadMoreBefore,
                                    moreAfter = state.threadMoreAfter,
                                    isLoadingContext = state.isLoadingThreadContext,
                                    highlightedMessageKey = state.highlightedMessageKey,
                                    onToggleStarMessage = viewModel::toggleStarMessage,
                                    onPutQuestionAway = viewModel::putQuestionAway,
                                    onOpenStarredInChat = { viewModel.openStarredMessages(openTarget) },
                                    onLoadOlderContext = { viewModel.loadMoreThreadContext(before = true) },
                                    onLoadNewerContext = { viewModel.loadMoreThreadContext(before = false) },
                                    onReturnToLatest = viewModel::returnToLatestMessages,
                                    waitingAlerts = state.waitingAlerts,
                                    hostLabels = state.hostLabels,
                                    hasConsoleAvailable = openTarget is ChatTarget.Agent &&
                                        AgentTerminalLogic.evaluate(
                                            card = agentCard,
                                            cards = state.cards,
                                            adminAgents = state.adminAgents,
                                            launchers = state.launchers,
                                        ) is TerminalAvailability.Available,
                                )

                                if (state.showGroupDetailSheet && group != null) {
                                    GroupDetailSheet(
                                        group = group,
                                        cards = state.cards,
                                        adminAgents = state.adminAgents,
                                        hostLabels = state.hostLabels,
                                        mutatingMemberIds = state.mutatingGroupMemberIds,
                                        isDeleting = state.isDeletingGroup,
                                        errorMessage = state.groupDetailErrorMessage,
                                        onAddMember = { agentId -> viewModel.addMemberToGroup(group.id, agentId) },
                                        onRemoveMember = { agentId -> viewModel.removeMemberFromGroup(group.id, agentId) },
                                        onDeleteGroup = { viewModel.deleteGroup(group) },
                                        onOpenOffline = viewModel.groupOpen::open
                                            .takeIf { state.groupOpen.supported && state.groupOpen.groupId == group.id },
                                        onDismiss = viewModel::closeGroupDetail,
                                    )
                                }

                                // A window of its own, over the terminal: it comes back when that closes.
                                if (state.showAgentDetailSheet && state.terminalUrl == null && openTarget is ChatTarget.Agent) {
                                    val agentRole = state.proposalsOverview?.roles?.firstOrNull {
                                        it.agent == openTarget.identity
                                    }
                                    AgentDetailSheet(
                                        agentIdentity = openTarget.identity,
                                        card = agentCard,
                                        cards = state.cards,
                                        adminAgents = state.adminAgents,
                                        hostLabels = state.hostLabels,
                                        groups = state.groups,
                                        role = agentRole,
                                        waitingAlerts = state.waitingAlerts,
                                        launchers = state.launchers,
                                        onOpenConsole = { openPanelTerminal(it.launcher.id, it.session.name) },
                                        onChoosePicture = { viewModel.pictures.choose(openTarget.identity) }
                                            .takeIf { state.pictures.supported },
                                        onDismiss = viewModel::closeAgentDetail,
                                    )
                                }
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
                                    favorites = state.favorites,
                                    favoritesSupported = state.favoritesSupported,
                                    isLoadingChats = state.isLoadingChats,
                                    showOfflineAgents = state.showOfflineAgents,
                                    proposalsSupported = state.proposalsSupported,
                                    openProposalsCount = state.proposalsOverview?.open?.size ?: 0,
                                    normsToConfirm = NormLogic.toReview(state.norms).sumOf { it.second.size },
                                    rolesByAgent = state.proposalsOverview?.roles?.associateBy { it.agent }.orEmpty(),
                                    savingRoleAgentIds = state.savingRoleAgentIds,
                                    roleSaveErrorMessage = state.roleSaveErrorMessage,
                                    waitingAlerts = state.waitingAlerts,
                                    waitingSupported = state.waitingSupported,
                                    unansweredConfirmations = state.unansweredConfirmations,
                                    retryingUnansweredIds = state.retryingUnansweredIds,
                                    dismissingUnansweredIds = state.dismissingUnansweredIds,
                                    unansweredErrorMessage = state.unansweredActionErrorMessage,
                                    focusUnansweredSection = state.focusUnansweredSection,
                                    onConsumedFocusUnanswered = viewModel::consumeFocusUnansweredSection,
                                    onDismissUnansweredError = viewModel::dismissUnansweredError,
                                    onRetryUnanswered = viewModel::retryUnansweredConfirmation,
                                    onDismissUnanswered = viewModel::dismissUnansweredConfirmation,
                                    onSelectTab = viewModel::selectTab,
                                    onRefreshApprovals = viewModel::refreshApprovals,
                                    onApprove = viewModel::approve,
                                    onReviewApproval = viewModel::openApproval,
                                    onDeny = viewModel::deny,
                                    onDismissError = viewModel::dismissError,
                                    onRefreshChats = viewModel::refreshChatsList,
                                    onRefreshAgents = viewModel::refreshAgents,
                                    onOpenRecord = viewModel.record::open,
                                    onOpenChat = viewModel::openChat,
                                    onToggleFavorite = viewModel::toggleFavorite,
                                    onCreateGroup = viewModel::openCreateGroup,
                                    onOpenStarred = { viewModel.openStarredMessages(null) },
                                    onOpenQuotas = viewModel::openQuotas,
                                    onOpenSessions = { viewModel.openSessions() },
                                    onOpenProposals = viewModel::openProposals,
                                    onSaveRole = viewModel::saveAgentRole,
                                    onClearRoleSaveError = viewModel::clearRoleSaveError,
                                    onOpenSettings = viewModel::openSettings,
                                    onOpenDevices = viewModel::openDevices,
                                    onOpenFiles = viewModel.files::open,
                                    onLogout = viewModel::logout,
                                )
                            }
                        }

                        if (state.showBiometricOffer && strongBiometricAvailable) {
                            BiometricEnrollmentOfferDialog(
                                defaultDeviceName = Build.MODEL ?: "Android",
                                onEnable = { chosenName -> launchBiometricEnroll(chosenName) },
                                onSkip = viewModel::dismissBiometricOffer,
                            )
                        }
                    }
                }
                // Over what was on screen, which is still there when it closes.
                val terminalCookie = state.session?.cookie
                if (state.terminalUrl != null && terminalCookie != null) {
                    TerminalScreen(
                        url = state.terminalUrl.orEmpty(),
                        cookie = terminalCookie,
                        onClose = viewModel::closeTerminal,
                        onUnauthorized = viewModel::terminalUnauthorized,
                        onOpenOutside = openOutside,
                    )
                }
                state.normDraft?.let { draft ->
                    NormEditorDialog(draft, state.groups, state.cards, onDismiss = viewModel::closeNorm)
                }
                }
            }
        }
    }

    private fun launchBiometricEnroll(deviceName: String) {
        val cipher = runCatching { viewModel.biometricStore.createEncryptCipher() }.getOrElse {
            viewModel.dismissBiometricOffer()
            return
        }
        val executor = ContextCompat.getMainExecutor(this)
        val prompt = BiometricPrompt(
            this,
            executor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    val authCipher = result.cryptoObject?.cipher ?: return
                    viewModel.enrollCurrentDevice(deviceName, authCipher)
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    viewModel.dismissBiometricOffer()
                }
            },
        )
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(getString(R.string.biometric_prompt_enroll_title))
            .setSubtitle(getString(R.string.biometric_prompt_enroll_subtitle))
            .setNegativeButtonText(getString(R.string.biometric_prompt_cancel))
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .build()
        prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
    }

    private fun launchBiometricUnlock() {
        val meta = viewModel.biometricStore.loadMetadata() ?: return
        val cipher = try {
            viewModel.biometricStore.createDecryptCipher()
        } catch (_: KeyPermanentlyInvalidatedException) {
            viewModel.onBiometricKeyInvalidated()
            return
        } catch (_: Exception) {
            viewModel.onBiometricKeyInvalidated()
            return
        }

        val executor = ContextCompat.getMainExecutor(this)
        val prompt = BiometricPrompt(
            this,
            executor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    val authCipher = result.cryptoObject?.cipher ?: return
                    val decrypted = runCatching {
                        viewModel.biometricStore.decryptSecret(authCipher)
                    }.getOrElse {
                        viewModel.onBiometricKeyInvalidated()
                        return
                    }
                    viewModel.signInWithDecryptedDevice(decrypted)
                }
            },
        )
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(getString(R.string.biometric_prompt_unlock_title))
            .setSubtitle(getString(R.string.biometric_prompt_unlock_subtitle, meta.deviceName))
            .setNegativeButtonText(getString(R.string.biometric_prompt_cancel))
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .build()
        prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleNotificationIntent(intent)
    }

    private fun handleNotificationIntent(intent: Intent?) {
        intent ?: return
        val tab = intent.getStringExtra(KoineNotificationHelper.EXTRA_OPEN_TAB)
        val chatType = intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_TYPE)
        val chatId = intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_ID)
        val draftText = intent.getStringExtra(KoineNotificationHelper.EXTRA_DRAFT_TEXT)
        when {
            chatType == "agent" && !chatId.isNullOrBlank() -> {
                viewModel.queueOpenChat(ChatTarget.Agent(chatId), initialDraft = draftText)
            }
            chatType == "group" && !chatId.isNullOrBlank() -> {
                val ns = intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_NS) ?: "default"
                val name = intent.getStringExtra(KoineNotificationHelper.EXTRA_CHAT_NAME)
                    ?: chatId.substringAfter(':', chatId)
                viewModel.queueOpenChat(ChatTarget.Group(chatId, ns, name), initialDraft = draftText)
            }
            tab == "approvals" -> {
                intent.getStringExtra(KoineNotificationHelper.EXTRA_APPROVAL_ID)?.let { id ->
                    viewModel.queueOpenApprovalFromNotification(id)
                    return
                }
                val focusUnanswered = intent.getStringExtra(KoineNotificationHelper.EXTRA_FOCUS_SECTION) == "unanswered"
                viewModel.queueSelectTabFromNotification(
                    dev.koine.android.ui.MainTab.Approvals,
                    focusUnanswered = focusUnanswered,
                )
            }
            tab == "chats" -> viewModel.queueSelectTabFromNotification(dev.koine.android.ui.MainTab.Chats)
            tab == "proposals" -> viewModel.queueOpenProposalsFromNotification()
        }
    }
}
