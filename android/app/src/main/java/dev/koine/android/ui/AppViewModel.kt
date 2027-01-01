package dev.koine.android.ui

import android.app.Application
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.koine.android.KoineApplication
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.approvals.QuestionChoice
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.chats.ChatSyncLogic
import dev.koine.android.data.chats.ChatSyncState
import dev.koine.android.data.launch.LaunchLogic
import dev.koine.android.data.launch.SessionPrefill
import dev.koine.android.ui.frequent.FrequentController
import dev.koine.android.ui.frequent.FrequentState
import dev.koine.android.data.approvals.UnseenRequests
import dev.koine.android.ui.approvals.ManagementController
import dev.koine.android.ui.approvals.ManagementState
import dev.koine.android.data.files.FilesLogic
import dev.koine.android.ui.files.FilesController
import dev.koine.android.ui.files.FilesState
import dev.koine.android.ui.groups.GroupOpenController
import dev.koine.android.ui.groups.GroupOpenState
import dev.koine.android.ui.pictures.PicturesController
import dev.koine.android.ui.pictures.PicturesState
import dev.koine.android.ui.wake.WakeController
import dev.koine.android.data.launch.SleepLogic
import dev.koine.android.ui.record.RecordController
import dev.koine.android.ui.terminal.TerminalData
import dev.koine.android.ui.record.RecordState
import dev.koine.android.data.launch.PendingSessionOpen
import dev.koine.android.data.launch.SessionOpenStatus
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.AskedQuestion
import dev.koine.android.data.model.ApprovalQuestion
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.DeviceRecord
import dev.koine.android.data.model.FailedOutgoingMessage
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.model.NamespaceRecord
import dev.koine.android.data.model.PendingAttachment
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalsOverview
import dev.koine.android.data.model.UnansweredConfirmation
import dev.koine.android.data.model.WaitingAlert
import dev.koine.android.data.model.NormsOverview
import dev.koine.android.data.norms.NormChange
import dev.koine.android.data.norms.NormDraft
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.norms.NormNotice
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.push.FcmTokenHelper
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.starred.StarredLogic
import dev.koine.android.data.storage.DecryptedDeviceCredential
import javax.crypto.Cipher
import dev.koine.android.ui.speech.ReadAloud
import dev.koine.android.ui.chats.CreateGroupDraft
import dev.koine.android.ui.chats.CreateGroupUiState
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.login.LoginUiState
import dev.koine.android.ui.login.LoginUiStep
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.time.Instant
import java.util.UUID

enum class ProposalActionOutcome {
    Success,
    ConflictOrNotFound,
    InlineError,
}

enum class AppScreen {
    Splash,
    OfflineRetry,
    Login,
    Main,
}

data class AppUiState(
    val screen: AppScreen = AppScreen.Splash,
    val loginState: LoginUiState = LoginUiState(),
    val session: ActiveSession? = null,
    val selectedTab: MainTab = MainTab.Chats,
    val hasChosenInitialTab: Boolean = false,
    val connectionIndicator: ConnectionIndicator = ConnectionIndicator.Offline,
    val approvals: List<ApprovalItem> = emptyList(),
    // The plan, long command or questions open to read or answer, and what was
    // chosen so far by approval id and question (in memory only).
    val openApprovalId: String? = null,
    val approvalChoices: Map<String, Map<String, QuestionChoice>> = emptyMap(),
    val cards: Map<String, AgentCard> = emptyMap(),
    val hostLabels: Map<String, String> = emptyMap(),
    val adminAgents: List<AdminAgentRecord> = emptyList(),
    val isLoadingApprovals: Boolean = false,
    val decidingIds: Set<String> = emptySet(),
    val errorMessage: String? = null,
    // Chats state
    val agentSummaries: List<AgentConversationSummary> = emptyList(),
    val groupSummaries: List<GroupConversationSummary> = emptyList(),
    val groups: List<GroupInfo> = emptyList(),
    val favorites: Set<String> = emptySet(),
    val favoritesSupported: Boolean = false,
    val isLoadingChats: Boolean = false,
    val openChat: ChatTarget? = null,
    val threadMessages: List<ChatMessage> = emptyList(),
    val threadAttachmentsEnabled: Boolean = false,
    val threadIsHistoryView: Boolean = false,
    val threadMoreBefore: Boolean = false,
    val threadMoreAfter: Boolean = false,
    val isLoadingThreadContext: Boolean = false,
    val highlightedMessageKey: String? = null,
    val isLoadingThread: Boolean = false,
    val isSendingMessage: Boolean = false,
    val threadErrorMessage: String? = null,
    // Starred messages
    val showStarredScreen: Boolean = false,
    val starredFilterChat: ChatTarget? = null,
    val starredMessages: List<ChatMessage> = emptyList(),
    val starredLimit: Int = 500,
    val isLoadingStarred: Boolean = false,
    val starredErrorMessage: String? = null,
    // Proposals and roles
    val showProposalsScreen: Boolean = false,
    val proposalsOverview: ProposalsOverview? = null,
    /** Null with an older koined. */
    val norms: NormsOverview? = null,
    val normDraft: NormDraft? = null,
    val normNotice: NormNotice? = null,
    val normBusy: Boolean = false,
    val proposalsSupported: Boolean = true,
    val isLoadingProposals: Boolean = false,
    val proposalsErrorMessage: String? = null,
    val decidingProposalIds: Set<String> = emptySet(),
    val proposalActionErrorMessage: String? = null,
    val savingRoleAgentIds: Set<String> = emptySet(),
    val roleSaveErrorMessage: String? = null,
    // Waiting-agent alerts (in-memory only, never persisted)
    val waitingAlerts: List<WaitingAlert> = emptyList(),
    val waitingSupported: Boolean = false,
    val busyWaitingIds: Set<String> = emptySet(),
    // Unanswered confirmations (in-memory only, never persisted)
    val unansweredConfirmations: List<UnansweredConfirmation> = emptyList(),
    val unansweredTotal: Int = 0,
    val unansweredSupported: Boolean = false,
    val retryingUnansweredIds: Set<String> = emptySet(),
    val dismissingUnansweredIds: Set<String> = emptySet(),
    val unansweredActionErrorMessage: String? = null,
    val focusUnansweredSection: Boolean = false,
    val drafts: Map<String, String> = emptyMap(),
    val pendingAttachments: Map<String, List<PendingAttachment>> = emptyMap(),
    val failedMessages: Map<String, List<FailedOutgoingMessage>> = emptyMap(),
    val toastMessage: String? = null,
    // Phase 2: Devices & Biometrics
    val showDevicesScreen: Boolean = false,
    val devices: List<DeviceRecord> = emptyList(),
    val pushAvailable: Boolean = true,
    val isLoadingDevices: Boolean = false,
    val revokingDeviceIds: Set<String> = emptySet(),
    val showBiometricOffer: Boolean = false,
    val requestNotificationPermission: Boolean = false,
    val restoreErrorMessage: String? = null,
    val isRetryingRestore: Boolean = false,
    // Quotas & Groups management
    val showQuotasScreen: Boolean = false,
    val showSessionsScreen: Boolean = false,
    val showSettingsScreen: Boolean = false,
    val showOfflineAgents: Boolean = false,
    val readAloudSpeed: Float = 1f,
    val launchers: List<LauncherInfo> = emptyList(),
    val frequent: FrequentState = FrequentState(),
    val record: RecordState = RecordState(),
    val files: FilesState = FilesState(),
    val groupOpen: GroupOpenState = GroupOpenState(),
    val pictures: PicturesState = PicturesState(),
    /** Agents asked to wake that have yet to connect. */
    val waking: Set<String> = emptySet(),
    /** The session's terminal over everything else, or none. */
    val terminalUrl: String? = null,
    val management: ManagementState = ManagementState(),
    val unseen: List<UnseenRequests> = emptyList(),
    val sessionPrefill: SessionPrefill? = null,
    val isLoadingLaunchers: Boolean = false,
    val isSubmittingSession: Boolean = false,
    val sessionsErrorMessage: String? = null,
    val sessionOpenStatus: SessionOpenStatus? = null,
    val showCreateGroupScreen: Boolean = false,
    val namespaces: List<NamespaceRecord> = emptyList(),
    val createGroupDraft: CreateGroupDraft = CreateGroupDraft(),
    val createGroupState: CreateGroupUiState = CreateGroupUiState(),
    val showGroupDetailSheet: Boolean = false,
    val showAgentDetailSheet: Boolean = false,
    val groupDetailErrorMessage: String? = null,
    val mutatingGroupMemberIds: Set<String> = emptySet(),
    val isDeletingGroup: Boolean = false,
)

class AppViewModel internal constructor(
    application: Application,
    private val httpClient: KoineHttpClient,
    private val sseClient: dev.koine.android.data.network.KoineSseClient,
    val biometricStore: dev.koine.android.data.storage.BiometricDeviceStore,
    autoRestoreSession: Boolean,
) : AndroidViewModel(application) {

    constructor(application: Application) : this(
        application = application,
        httpClient = (application as KoineApplication).httpClient,
        sseClient = application.sseClient,
        biometricStore = application.biometricDeviceStore,
        autoRestoreSession = true,
    )

    private val app = application
    private val notifications = (application as? KoineApplication)?.messageNotifications
    private val settingsStore = (application as? KoineApplication)?.appSettingsStore

    private val _uiState = MutableStateFlow(
        AppUiState(
            loginState = LoginUiState(
                serverUrl = httpClient.lastServerUrl(),
                canBiometricSignIn = biometricStore.hasEnrolledDevice(),
            ),
            showOfflineAgents = settingsStore?.loadShowOfflineAgents() ?: false,
            readAloudSpeed = ReadAloud.loadSpeed(application),
        ),
    )
    val uiState: StateFlow<AppUiState> = _uiState.asStateFlow()

    private var isInForeground = false
    private var sseJob: Job? = null
    private var approvalRefreshJob: Job? = null
    private var pendingOpenApprovalId: String? = null
    private var sessionWatchJob: Job? = null
    private var pendingSessionOpen: PendingSessionOpen? = null
    private var lastLauncherReply: ChatMessage? = null
    private data class InFlightSend(
        val job: Job,
        val targetKey: String,
        val text: String,
    )

    private var pendingDeepLinkChat: ChatTarget? = null
    private var pendingDeepLinkTab: MainTab? = null
    private var pendingDeepLinkProposals: Boolean = false
    private var chatSync = ChatSyncState()
    private val favoriteJobs = mutableListOf<Job>()
    private val inFlightSends = mutableListOf<InFlightSend>()
    private val favoriteMutex = kotlinx.coroutines.sync.Mutex()
    private val proposalsLoadSeq = java.util.concurrent.atomic.AtomicLong(0L)
    private val normsLoadSeq = java.util.concurrent.atomic.AtomicLong(0L)
    private val waitingLoadSeq = java.util.concurrent.atomic.AtomicLong(0L)
    private val unansweredLoadSeq = java.util.concurrent.atomic.AtomicLong(0L)

    val frequent = FrequentController(
        context = application,
        api = httpClient,
        scope = viewModelScope,
        hostLabels = { _uiState.value.hostLabels },
        onLaunchers = { list -> _uiState.update { it.copy(launchers = list) } },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        update = { change -> _uiState.update { it.copy(frequent = change(it.frequent)) } },
    )

    val management = ManagementController(
        api = httpClient,
        scope = viewModelScope,
        state = { _uiState.value.management },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        onChanged = { viewModelScope.launch { fetchApprovalsInternal(showLoadingIfEmpty = false) } },
        update = { next -> _uiState.update { it.copy(management = next) } },
        updateUnseen = { change -> _uiState.update { it.copy(unseen = change(it.unseen)) } },
        onError = { text -> _uiState.update { it.copy(toastMessage = text) } },
    )

    val files = FilesController(
        context = application,
        api = httpClient,
        scope = viewModelScope,
        state = { _uiState.value.files },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        onDeleted = { keys ->
            _uiState.update {
                it.copy(
                    threadMessages = FilesLogic.withoutFiles(it.threadMessages, keys),
                    starredMessages = FilesLogic.withoutFiles(it.starredMessages, keys),
                )
            }
        },
        say = { text -> _uiState.update { it.copy(toastMessage = text) } },
        update = { change -> _uiState.update { it.copy(files = change(it.files)) } },
    )

    val groupOpen = GroupOpenController(
        context = application,
        api = httpClient,
        scope = viewModelScope,
        state = { _uiState.value.groupOpen },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        say = { text -> _uiState.update { it.copy(toastMessage = text) } },
        update = { change -> _uiState.update { it.copy(groupOpen = change(it.groupOpen)) } },
    )

    val pictures = PicturesController(
        api = httpClient,
        scope = viewModelScope,
        state = { _uiState.value.pictures },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        update = { change -> _uiState.update { it.copy(pictures = change(it.pictures)) } },
    )

    val waker = WakeController(
        context = application,
        api = httpClient,
        scope = viewModelScope,
        sleeping = { agent ->
            _uiState.value.let { SleepLogic.sleeping(it.cards[agent], it.launchers, System.currentTimeMillis()) }
        },
        isOnline = { agent -> _uiState.value.cards[agent]?.online == true },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        say = { text -> _uiState.update { it.copy(toastMessage = text) } },
        update = { waking -> _uiState.update { it.copy(waking = waking) } },
    )

    val record = RecordController(
        context = application,
        api = httpClient,
        scope = viewModelScope,
        state = { _uiState.value.record },
        cards = { _uiState.value.cards },
        describe = ::formatGeneralError,
        onUnauthorized = ::handleSessionExpired,
        onCleared = {
            viewModelScope.launch { loadUnansweredInternal() }
            management.refreshUnseen()
        },
        onSent = { agent ->
            _uiState.update { it.copy(toastMessage = app.getString(R.string.record_sent)) }
            openChat(ChatTarget.Agent(agent))
        },
        update = { change -> _uiState.update { it.copy(record = change(it.record)) } },
    )

    init {
        if (autoRestoreSession) {
            restoreSession()
        }
    }

    private fun restoreSession() {
        viewModelScope.launch {
            _uiState.update { it.copy(isRetryingRestore = true, restoreErrorMessage = null) }
            val result = httpClient.restoreSession()
            when (
                val outcome = SessionStateLogic.evaluateRestoreResult(
                    result = result,
                    lastServerUrl = httpClient.lastServerUrl(),
                    hasEnrolledBiometricDevice = biometricStore.hasEnrolledDevice(),
                )
            ) {
                is RestoreOutcome.Authenticated -> {
                    _uiState.update { it.copy(isRetryingRestore = false, restoreErrorMessage = null) }
                    enterAuthenticated(outcome.session)
                }
                is RestoreOutcome.ShowLogin -> {
                    _uiState.update {
                        it.copy(
                            screen = AppScreen.Login,
                            isRetryingRestore = false,
                            restoreErrorMessage = null,
                            loginState = outcome.loginState,
                        )
                    }
                }
                is RestoreOutcome.ShowOfflineRetry -> {
                    _uiState.update {
                        it.copy(
                            screen = AppScreen.OfflineRetry,
                            isRetryingRestore = false,
                            restoreErrorMessage = formatGeneralError(outcome.error),
                        )
                    }
                }
            }
        }
    }

    fun retryRestoreSession() {
        restoreSession()
    }

    fun signInWithAnotherAccount() {
        proposalsLoadSeq.incrementAndGet()
        waitingLoadSeq.incrementAndGet()
        normsLoadSeq.incrementAndGet()
        frequent.reset()
        record.reset()
        files.reset()
        groupOpen.reset()
        pictures.reset()
        waker.reset()
        TerminalData.clear(app)
        management.reset()
        unansweredLoadSeq.incrementAndGet()
        ReadAloud.stop()
        notifications?.clear()
        httpClient.clearLocalSession()
        val showOffline = settingsStore?.loadShowOfflineAgents() ?: _uiState.value.showOfflineAgents
        val speed = ReadAloud.loadSpeed(app)
        _uiState.update {
            SessionStateLogic.buildLoggedOutState(
                lastServerUrl = httpClient.lastServerUrl(),
                hasEnrolledBiometricDevice = biometricStore.hasEnrolledDevice(),
                showOfflineAgents = showOffline,
                readAloudSpeed = speed,
            )
        }
    }

    fun onForegroundStart() {
        isInForeground = true
        notifications?.showing(_uiState.value.openChat)
        if (_uiState.value.screen == AppScreen.Main) {
            startLiveLoops()
            viewModelScope.launch {
                refreshGroupsOnly()
            }
        }
    }

    fun onForegroundStop() {
        isInForeground = false
        notifications?.showing(null)
        stopLiveLoops()
    }

    fun onServerUrlChange(value: String) {
        _uiState.update {
            it.copy(loginState = it.loginState.copy(serverUrl = value, errorMessage = null))
        }
    }

    fun onUsernameChange(value: String) {
        _uiState.update {
            it.copy(loginState = it.loginState.copy(username = value, errorMessage = null))
        }
    }

    fun onPasswordChange(value: String) {
        _uiState.update {
            it.copy(loginState = it.loginState.copy(password = value, errorMessage = null))
        }
    }

    fun onTotpCodeChange(value: String) {
        _uiState.update {
            it.copy(loginState = it.loginState.copy(totpCode = value, errorMessage = null))
        }
    }

    fun onBackToCredentials() {
        _uiState.update {
            it.copy(
                loginState = it.loginState.copy(
                    step = LoginUiStep.Credentials,
                    totpCode = "",
                    ticket = "",
                    errorMessage = null,
                    isLoading = false,
                ),
            )
        }
    }

    fun submitCredentials() {
        val current = _uiState.value.loginState
        val normalized = KoineHttpClient.normalizeServerUrl(current.serverUrl)
        if (normalized == null) {
            _uiState.update {
                it.copy(
                    loginState = it.loginState.copy(
                        errorMessage = app.getString(R.string.error_invalid_url),
                    ),
                )
            }
            return
        }

        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    loginState = it.loginState.copy(
                        serverUrl = normalized,
                        isLoading = true,
                        errorMessage = null,
                        sessionExpiredNotice = false,
                    ),
                )
            }

            when (val result = httpClient.login(normalized, current.username, current.password)) {
                is ApiResult.Success -> {
                    when (val step = result.value) {
                        is LoginStepResult.RequireCode -> {
                            _uiState.update {
                                it.copy(
                                    loginState = it.loginState.copy(
                                        step = LoginUiStep.Totp,
                                        ticket = step.ticket,
                                        password = "",
                                        totpCode = "",
                                        isLoading = false,
                                        errorMessage = null,
                                    ),
                                )
                            }
                        }
                        LoginStepResult.RequireEnrollInWeb -> {
                            _uiState.update {
                                it.copy(
                                    loginState = it.loginState.copy(
                                        step = LoginUiStep.EnrollInWeb,
                                        password = "",
                                        isLoading = false,
                                        errorMessage = null,
                                    ),
                                )
                            }
                        }
                    }
                }
                is ApiResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            loginState = it.loginState.copy(
                                isLoading = false,
                                errorMessage = formatAuthError(result.error, isTotpStep = false),
                            ),
                        )
                    }
                }
            }
        }
    }

    fun submitTotp() {
        val current = _uiState.value.loginState
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    loginState = it.loginState.copy(isLoading = true, errorMessage = null),
                )
            }

            when (val result = httpClient.verifyTotp(current.serverUrl, current.ticket, current.totpCode)) {
                is ApiResult.Success -> enterAuthenticated(result.value, offerBiometric = !biometricStore.hasEnrolledDevice())
                is ApiResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            loginState = it.loginState.copy(
                                isLoading = false,
                                errorMessage = formatAuthError(result.error, isTotpStep = true),
                            ),
                        )
                    }
                }
            }
        }
    }

    fun selectTab(tab: MainTab) {
        _uiState.update { it.copy(selectedTab = tab, hasChosenInitialTab = true) }
        if (tab == MainTab.Chats) refreshChatsList()
        if (tab == MainTab.Agents) refreshAgents()
    }

    fun refreshApprovals() {
        management.refreshUnseen()
        viewModelScope.launch {
            fetchApprovalsInternal(showLoadingIfEmpty = true)
            loadWaitingInternal()
            loadUnansweredInternal()
        }
    }

    /** From the list: never what has a text or questions of its own to show first. */
    fun approve(item: ApprovalItem) {
        if (item.truncated || ApprovalLogic.needsReview(item)) return
        decideApproval(item, approved = true, reason = null)
    }

    /** From its own screen, whose button comes after the whole text and the questions. */
    fun approveReviewed(item: ApprovalItem) {
        if (item.truncated || _uiState.value.openApprovalId != item.id) return
        val answers = ApprovalLogic.answers(item, _uiState.value.approvalChoices[item.id].orEmpty()) ?: return
        decideApproval(
            item,
            approved = true,
            reason = null,
            whole = !item.detail.isNullOrEmpty(),
            answers = answers,
        )
    }

    fun openApproval(item: ApprovalItem) {
        _uiState.update { it.copy(openApprovalId = item.id, errorMessage = null) }
    }

    fun closeApproval() {
        _uiState.update { it.copy(openApprovalId = null) }
    }

    fun toggleApprovalOption(item: ApprovalItem, question: ApprovalQuestion, label: String) {
        changeApprovalChoice(item, question) { ApprovalLogic.toggleOption(question, it, label) }
    }

    fun writeApprovalAnswer(item: ApprovalItem, question: ApprovalQuestion, text: String) {
        changeApprovalChoice(item, question) { ApprovalLogic.writeOther(question, it, text) }
    }

    private fun changeApprovalChoice(
        item: ApprovalItem,
        question: ApprovalQuestion,
        change: (QuestionChoice) -> QuestionChoice,
    ) {
        _uiState.update { state ->
            val all = state.approvalChoices[item.id].orEmpty()
            val next = change(all[question.question] ?: QuestionChoice())
            state.copy(approvalChoices = state.approvalChoices + (item.id to (all + (question.question to next))))
        }
    }

    /** Tapping the notification of a plan or a question opens it, if it still waits. */
    fun queueOpenApprovalFromNotification(approvalId: String) {
        pendingOpenApprovalId = approvalId
        _uiState.update { it.copy(openApprovalId = null) }
        queueSelectTabFromNotification(MainTab.Approvals)
    }

    fun deny(item: ApprovalItem, reason: String?) {
        decideApproval(item, approved = false, reason = reason)
    }

    fun dismissError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun clearToast() {
        _uiState.update { it.copy(toastMessage = null) }
    }

    // ---- Phase 2: Devices, Biometrics & Push ----

    fun dismissBiometricOffer() {
        _uiState.update { it.copy(showBiometricOffer = false) }
    }

    fun clearNotificationPermissionRequest() {
        _uiState.update { it.copy(requestNotificationPermission = false) }
    }

    fun enrollCurrentDevice(deviceName: String, authenticatedCipher: Cipher) {
        val session = httpClient.currentSession() ?: return
        viewModelScope.launch {
            when (val res = httpClient.createDevice(deviceName)) {
                is ApiResult.Success -> {
                    val created = res.value
                    val saved = runCatching {
                        biometricStore.saveEncryptedSecret(
                            serverUrl = session.serverUrl,
                            deviceId = created.id,
                            deviceName = created.name,
                            secret = created.secret,
                            authenticatedCipher = authenticatedCipher,
                        )
                    }
                    if (saved.isFailure) {
                        // Avoid leaving an orphaned device in koined if Keystore encryption fails.
                        httpClient.revokeDevice(created.id)
                        biometricStore.clearDeviceCredential()
                        _uiState.update {
                            it.copy(
                                showBiometricOffer = false,
                                errorMessage = app.getString(
                                    R.string.error_generic,
                                    saved.exceptionOrNull()?.message ?: "keystore error",
                                ),
                            )
                        }
                        return@launch
                    }
                    _uiState.update {
                        it.copy(
                            showBiometricOffer = false,
                            pushAvailable = created.pushAvailable,
                            requestNotificationPermission = created.pushAvailable,
                            toastMessage = if (!created.pushAvailable) {
                                app.getString(R.string.devices_push_unavailable)
                            } else {
                                null
                            },
                        )
                    }
                    syncFcmTokenIfEnrolled()
                }
                is ApiResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            showBiometricOffer = false,
                            errorMessage = formatGeneralError(res.error),
                        )
                    }
                }
            }
        }
    }

    fun signInWithDecryptedDevice(credential: DecryptedDeviceCredential) {
        viewModelScope.launch {
            _uiState.update {
                it.copy(loginState = it.loginState.copy(isLoading = true, errorMessage = null, infoNotice = null))
            }
            when (val res = httpClient.loginWithDevice(credential.serverUrl, credential.deviceId, credential.secret)) {
                is ApiResult.Success -> {
                    enterAuthenticated(res.value, offerBiometric = false)
                    syncFcmTokenIfEnrolled()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        biometricStore.clearDeviceCredential()
                        _uiState.update {
                            it.copy(
                                loginState = it.loginState.copy(
                                    isLoading = false,
                                    canBiometricSignIn = false,
                                    infoNotice = app.getString(R.string.biometric_revoked_notice),
                                ),
                            )
                        }
                    } else {
                        _uiState.update {
                            it.copy(
                                loginState = it.loginState.copy(
                                    isLoading = false,
                                    errorMessage = formatAuthError(res.error, isTotpStep = false),
                                ),
                            )
                        }
                    }
                }
            }
        }
    }

    fun onBiometricKeyInvalidated() {
        biometricStore.clearDeviceCredential()
        _uiState.update {
            it.copy(
                loginState = it.loginState.copy(
                    canBiometricSignIn = false,
                    infoNotice = app.getString(R.string.biometric_invalidated_notice),
                ),
            )
        }
    }

    fun openDevices() {
        _uiState.update { it.copy(showDevicesScreen = true, isLoadingDevices = true) }
        refreshDevices()
    }

    fun closeDevices() {
        _uiState.update { it.copy(showDevicesScreen = false) }
    }

    fun refreshDevices() {
        viewModelScope.launch {
            when (val res = httpClient.listDevices()) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            devices = res.value.devices,
                            pushAvailable = res.value.pushAvailable,
                            isLoadingDevices = false,
                        )
                    }
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(isLoadingDevices = false) }
                    if (res.error is ApiError.Unauthorized) handleSessionExpired()
                }
            }
        }
    }

    fun revokeDevice(device: DeviceRecord) {
        viewModelScope.launch {
            _uiState.update { it.copy(revokingDeviceIds = it.revokingDeviceIds + device.id) }
            when (val res = httpClient.revokeDevice(device.id)) {
                is ApiResult.Success -> {
                    val localId = biometricStore.loadMetadata()?.deviceId
                    if (device.current || device.id == localId) {
                        biometricStore.clearDeviceCredential()
                    }
                    _uiState.update {
                        it.copy(
                            devices = it.devices.filterNot { d -> d.id == device.id },
                            revokingDeviceIds = it.revokingDeviceIds - device.id,
                        )
                    }
                    if (device.current) {
                        handleSessionExpired()
                    }
                }
                is ApiResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            revokingDeviceIds = it.revokingDeviceIds - device.id,
                            errorMessage = formatGeneralError(res.error),
                        )
                    }
                }
            }
        }
    }

    fun syncFcmTokenIfEnrolled() {
        val deviceId = biometricStore.loadMetadata()?.deviceId ?: return
        viewModelScope.launch {
            val token = FcmTokenHelper.fetchTokenOrNull(app) ?: return@launch
            httpClient.setPushToken(deviceId, token)
        }
    }

    // ---- Chats ----

    fun refreshChatsList() {
        pictures.load()
        refreshLaunchersSilently()
        viewModelScope.launch {
            fetchConversationsAndGroups(showLoadingIfEmpty = true)
        }
    }

    fun refreshAgents() {
        pictures.load()
        refreshLaunchersSilently()
        refreshAdminAgents()
        frequent.load()
    }

    fun refreshAdminAgents() {
        viewModelScope.launch {
            when (val res = httpClient.fetchAdminAgents()) {
                is ApiResult.Success -> _uiState.update { it.copy(adminAgents = res.value) }
                is ApiResult.Failure -> if (res.error is ApiError.Unauthorized) handleSessionExpired()
            }
        }
    }

    // ---- Quotas ----

    fun openQuotas() {
        _uiState.update { it.copy(showQuotasScreen = true) }
        refreshAdminAgents()
    }

    fun closeQuotas() {
        _uiState.update { it.copy(showQuotasScreen = false) }
    }

    // ---- Settings ----

    fun openSettings() {
        _uiState.update {
            it.copy(
                showSettingsScreen = true,
                showOfflineAgents = settingsStore?.loadShowOfflineAgents() ?: it.showOfflineAgents,
                readAloudSpeed = ReadAloud.loadSpeed(app),
            )
        }
    }

    fun closeSettings() {
        _uiState.update { it.copy(showSettingsScreen = false) }
    }

    fun setShowOfflineAgents(show: Boolean) {
        settingsStore?.saveShowOfflineAgents(show)
        _uiState.update { it.copy(showOfflineAgents = show) }
    }

    fun setReadAloudSpeed(rate: Float) {
        ReadAloud.setSpeed(app, rate)
        _uiState.update { it.copy(readAloudSpeed = ReadAloud.speed.value) }
    }

    // ---- Sessions (Launchers) ----

    fun openSessions(prefill: SessionPrefill? = null) {
        _uiState.update { it.copy(showSessionsScreen = true, sessionsErrorMessage = null, sessionPrefill = prefill) }
        refreshLaunchers()
    }

    fun closeSessions() {
        sessionWatchJob?.cancel()
        sessionWatchJob = null
        _uiState.update { it.copy(showSessionsScreen = false, sessionsErrorMessage = null, sessionPrefill = null) }
        frequent.load()
    }

    fun dismissSessionOpenStatus() {
        sessionWatchJob?.cancel()
        sessionWatchJob = null
        pendingSessionOpen = null
        lastLauncherReply = null
        _uiState.update { it.copy(sessionOpenStatus = null) }
    }

    fun openChatFromSessions(target: ChatTarget.Agent) {
        closeSessions()
        dismissSessionOpenStatus()
        openChat(target)
    }

    fun refreshLaunchers() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoadingLaunchers = true) }
            when (val res = httpClient.fetchLaunchers()) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            launchers = res.value,
                            isLoadingLaunchers = false,
                            sessionsErrorMessage = null,
                        )
                    }
                    reevaluatePendingSessionOpen()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update {
                            it.copy(
                                isLoadingLaunchers = false,
                                sessionsErrorMessage = formatGeneralError(res.error),
                            )
                        }
                    }
                }
            }
        }
    }

    fun startLauncherSession(
        launcherId: String,
        client: String,
        project: String,
        firstMessage: String?,
    ) {
        val current = _uiState.value
        if (current.isSubmittingSession || current.sessionOpenStatus is SessionOpenStatus.Opening) {
            return
        }
        val launcher = current.launchers.firstOrNull { it.id == launcherId }
        val baselineSessions = launcher?.sessions?.mapTo(mutableSetOf()) { it.name }.orEmpty()
        val baselineOnlineAgents = current.cards.values
            .filter { it.online }
            .mapTo(mutableSetOf()) { it.identity }

        _uiState.update {
            it.copy(
                isSubmittingSession = true,
                sessionsErrorMessage = null,
                sessionOpenStatus = null,
            )
        }
        viewModelScope.launch {
            when (val res = httpClient.startLauncherSession(launcherId, client, project, firstMessage)) {
                is ApiResult.Success -> {
                    val pending = PendingSessionOpen(
                        commandMessageId = res.value.id,
                        launcherId = launcherId,
                        host = launcher?.host.orEmpty(),
                        client = client,
                        project = project,
                        startedAtMs = System.currentTimeMillis(),
                        baselineSessionNames = baselineSessions,
                        baselineOnlineAgentIds = baselineOnlineAgents,
                    )
                    pendingSessionOpen = pending
                    lastLauncherReply = null
                    _uiState.update {
                        it.copy(
                            isSubmittingSession = false,
                            sessionOpenStatus = SessionOpenStatus.Opening,
                        )
                    }
                    startSessionOpenWatch()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        val msg = when (val err = res.error) {
                            is ApiError.RateLimited -> app.getString(R.string.sessions_rate_limited, err.retryAfterSeconds)
                            is ApiError.BadRequest -> err.message.ifBlank { formatGeneralError(err) }
                            else -> formatGeneralError(err)
                        }
                        _uiState.update {
                            it.copy(
                                isSubmittingSession = false,
                                sessionsErrorMessage = msg,
                            )
                        }
                    }
                }
            }
        }
    }

    private fun startSessionOpenWatch() {
        sessionWatchJob?.cancel()
        sessionWatchJob = viewModelScope.launch {
            while (isActive) {
                delay(2_500L)
                val pending = pendingSessionOpen ?: break
                val statusBefore = _uiState.value.sessionOpenStatus
                val stillWaitingForAgent = statusBefore is SessionOpenStatus.Opened && statusBefore.agentIdentity == null
                if (statusBefore !is SessionOpenStatus.Opening && !stillWaitingForAgent) {
                    break
                }
                when (val res = httpClient.fetchLaunchers()) {
                    is ApiResult.Success -> {
                        _uiState.update { it.copy(launchers = res.value) }
                    }
                    is ApiResult.Failure -> {
                        if (res.error is ApiError.Unauthorized) {
                            handleSessionExpired()
                            break
                        }
                    }
                }
                val nextStatus = reevaluatePendingSessionOpen()
                if (nextStatus !is SessionOpenStatus.Opening &&
                    !(nextStatus is SessionOpenStatus.Opened && nextStatus.agentIdentity == null)
                ) {
                    break
                }
                if (stillWaitingForAgent && System.currentTimeMillis() - pending.startedAtMs >= LaunchLogic.OPEN_TIMEOUT_MS) {
                    break
                }
            }
        }
    }

    private fun reevaluatePendingSessionOpen(): SessionOpenStatus? {
        val pending = pendingSessionOpen ?: return null
        val state = _uiState.value
        val nextStatus = LaunchLogic.evaluatePendingOpen(
            pending = pending,
            launchers = state.launchers,
            cards = state.cards,
            replyMessage = lastLauncherReply,
            nowMs = System.currentTimeMillis(),
        )
        _uiState.update { it.copy(sessionOpenStatus = nextStatus) }
        return nextStatus
    }

    // ---- Groups management ----

    fun toggleFavorite(target: ChatTarget) {
        if (!chatSync.favoritesSupported) return
        val key = target.key
        val sessionGen = chatSync.sessionGeneration
        val (nextSync, nextOn) = ChatSyncLogic.beginFavoriteToggle(chatSync, key)
        chatSync = nextSync
        publishChatSyncState()

        val job = viewModelScope.launch {
            favoriteMutex.lock()
            try {
                if (sessionGen != chatSync.sessionGeneration) return@launch
                val res = if (nextOn) {
                    httpClient.addFavorite(target.favoriteKind, target.favoriteId)
                } else {
                    httpClient.removeFavorite(target.favoriteKind, target.favoriteId)
                }
                if (sessionGen != chatSync.sessionGeneration) return@launch
                when (res) {
                    is ApiResult.Success -> {
                        chatSync = ChatSyncLogic.completeFavoriteToggleSuccess(
                            state = chatSync,
                            sessionGeneration = sessionGen,
                            key = key,
                            appliedOn = nextOn,
                        )
                        publishChatSyncState()
                    }
                    is ApiResult.Failure -> {
                        if (res.error is ApiError.Unauthorized) {
                            handleSessionExpired()
                            return@launch
                        }
                        chatSync = ChatSyncLogic.completeFavoriteToggleFailure(
                            state = chatSync,
                            sessionGeneration = sessionGen,
                            key = key,
                            attemptedOn = nextOn,
                        )
                        publishChatSyncState()
                        val msg = when (res.error) {
                            is ApiError.Conflict -> app.getString(R.string.chats_favorite_limit_error)
                            else -> app.getString(R.string.chats_favorite_error, formatGeneralError(res.error))
                        }
                        _uiState.update { it.copy(toastMessage = msg) }
                        // Reload from server in case the mutation succeeded before the response was lost.
                        fetchConversationsAndGroups(showLoadingIfEmpty = false)
                    }
                }
            } finally {
                favoriteMutex.unlock()
            }
        }
        favoriteJobs.add(job)
        job.invokeOnCompletion { favoriteJobs.remove(job) }
    }

    fun openCreateGroup() {
        _uiState.update {
            it.copy(
                showCreateGroupScreen = true,
                createGroupState = it.createGroupState.copy(errorMessage = null),
            )
        }
        viewModelScope.launch {
            refreshNamespaces()
            refreshAdminAgents()
        }
    }

    fun updateCreateGroupDraft(draft: CreateGroupDraft) {
        _uiState.update {
            it.copy(
                createGroupDraft = draft,
                createGroupState = it.createGroupState.copy(errorMessage = null),
            )
        }
    }

    fun closeCreateGroup() {
        _uiState.update {
            it.copy(
                showCreateGroupScreen = false,
                createGroupState = CreateGroupUiState(),
            )
        }
    }

    fun createGroup(
        namespace: String,
        name: String,
        description: String,
        memberIds: List<String>,
    ) {
        if (_uiState.value.createGroupState.isSubmitting) return
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    createGroupState = it.createGroupState.copy(
                        isSubmitting = true,
                        errorMessage = null,
                    ),
                )
            }
            when (val res = httpClient.createGroup(namespace, name, description)) {
                is ApiResult.Success -> {
                    val groupId = "$namespace:$name"
                    refreshGroupsOnly()
                    val failed = LinkedHashMap<String, String>()
                    for (memberId in memberIds) {
                        when (val addRes = httpClient.addGroupMember(groupId, memberId)) {
                            is ApiResult.Success -> Unit
                            is ApiResult.Failure -> {
                                if (addRes.error is ApiError.Unauthorized) {
                                    handleSessionExpired()
                                    return@launch
                                }
                                failed[memberId] = formatGeneralError(addRes.error)
                            }
                        }
                    }
                    refreshGroupsOnly()
                    if (failed.isEmpty()) {
                        _uiState.update {
                            it.copy(
                                showCreateGroupScreen = false,
                                createGroupDraft = CreateGroupDraft(),
                                createGroupState = CreateGroupUiState(),
                                toastMessage = app.getString(R.string.groups_created_toast, name),
                            )
                        }
                        openChat(ChatTarget.Group(groupId = groupId, namespace = namespace, name = name))
                    } else {
                        _uiState.update {
                            it.copy(
                                createGroupDraft = CreateGroupDraft(),
                                createGroupState = CreateGroupUiState(
                                    isSubmitting = false,
                                    createdGroupId = groupId,
                                    createdNamespace = namespace,
                                    createdGroupName = name,
                                    failedMembers = failed,
                                ),
                            )
                        }
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                        return@launch
                    }
                    val msg = when (res.error) {
                        is ApiError.Conflict -> app.getString(R.string.groups_error_already_exists)
                        is ApiError.BadRequest -> res.error.message.ifBlank { formatGeneralError(res.error) }
                        else -> formatGeneralError(res.error)
                    }
                    _uiState.update {
                        it.copy(
                            createGroupState = it.createGroupState.copy(
                                isSubmitting = false,
                                errorMessage = msg,
                            ),
                        )
                    }
                }
            }
        }
    }

    fun retryFailedGroupMembers() {
        val current = _uiState.value.createGroupState
        val groupId = current.createdGroupId ?: return
        if (current.isSubmitting || current.failedMembers.isEmpty()) return

        viewModelScope.launch {
            _uiState.update {
                it.copy(createGroupState = it.createGroupState.copy(isSubmitting = true))
            }
            val stillFailed = LinkedHashMap<String, String>()
            for (memberId in current.failedMembers.keys) {
                when (val addRes = httpClient.addGroupMember(groupId, memberId)) {
                    is ApiResult.Success -> Unit
                    is ApiResult.Failure -> {
                        if (addRes.error is ApiError.Unauthorized) {
                            handleSessionExpired()
                            return@launch
                        }
                        stillFailed[memberId] = formatGeneralError(addRes.error)
                    }
                }
            }
            refreshGroupsOnly()
            if (stillFailed.isEmpty()) {
                _uiState.update {
                    it.copy(
                        showCreateGroupScreen = false,
                        createGroupState = CreateGroupUiState(),
                        toastMessage = app.getString(R.string.groups_created_toast, current.createdGroupName),
                    )
                }
                openChat(
                    ChatTarget.Group(
                        groupId = groupId,
                        namespace = current.createdNamespace,
                        name = current.createdGroupName,
                    ),
                )
            } else {
                _uiState.update {
                    it.copy(
                        createGroupState = current.copy(
                            isSubmitting = false,
                            failedMembers = stillFailed,
                        ),
                    )
                }
            }
        }
    }

    fun openCreatedGroup() {
        val current = _uiState.value.createGroupState
        val groupId = current.createdGroupId ?: return
        _uiState.update {
            it.copy(
                showCreateGroupScreen = false,
                createGroupState = CreateGroupUiState(),
            )
        }
        openChat(
            ChatTarget.Group(
                groupId = groupId,
                namespace = current.createdNamespace,
                name = current.createdGroupName,
            ),
        )
    }

    fun openGroupDetail() {
        _uiState.update { it.copy(showGroupDetailSheet = true, groupDetailErrorMessage = null) }
        refreshAdminAgents()
        val target = _uiState.value.openChat as? ChatTarget.Group ?: return
        val name = _uiState.value.groups.firstOrNull { it.id == target.groupId }?.displayName ?: target.name
        groupOpen.look(target.groupId, name)
    }

    fun closeGroupDetail() {
        _uiState.update { it.copy(showGroupDetailSheet = false, groupDetailErrorMessage = null) }
    }

    /** Where an agent's approvals are turned on and off. */
    fun openManagement(agent: String) {
        openChat(ChatTarget.Agent(agent))
        openAgentDetail()
    }

    fun openTerminal(url: String) {
        if (url.isNotEmpty()) _uiState.update { it.copy(terminalUrl = url) }
    }

    fun closeTerminal() {
        if (_uiState.value.terminalUrl == null) return
        _uiState.update { it.copy(terminalUrl = null) }
        refreshLaunchersSilently()
    }

    /** koined refused something of the terminal's page: if the session is over, the app signs in again. */
    fun terminalUnauthorized() {
        viewModelScope.launch {
            val res = httpClient.refreshSession()
            if (res is ApiResult.Failure && res.error is ApiError.Unauthorized) handleSessionExpired()
        }
    }

    fun openAgentDetail() {
        _uiState.update { it.copy(showAgentDetailSheet = true) }
        (_uiState.value.openChat as? ChatTarget.Agent)?.let { management.load(it.identity) }
        refreshAdminAgents()
        refreshLaunchersSilently()
        if (_uiState.value.proposalsOverview == null) {
            viewModelScope.launch { loadProposalsInternal(showLoading = false) }
        }
    }

    fun closeAgentDetail() {
        _uiState.update { it.copy(showAgentDetailSheet = false) }
    }

    private fun refreshLaunchersSilently() {
        viewModelScope.launch {
            when (val res = httpClient.fetchLaunchers()) {
                is ApiResult.Success -> {
                    _uiState.update { it.copy(launchers = res.value) }
                    reevaluatePendingSessionOpen()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    }
                }
            }
        }
    }

    fun addMemberToGroup(groupId: String, agentId: String) {
        if (agentId in _uiState.value.mutatingGroupMemberIds) return
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    mutatingGroupMemberIds = it.mutatingGroupMemberIds + agentId,
                    groupDetailErrorMessage = null,
                )
            }
            when (val res = httpClient.addGroupMember(groupId, agentId)) {
                is ApiResult.Success -> {
                    refreshGroupsOnly()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update { it.copy(groupDetailErrorMessage = formatGeneralError(res.error)) }
                    }
                }
            }
            _uiState.update { it.copy(mutatingGroupMemberIds = it.mutatingGroupMemberIds - agentId) }
        }
    }

    fun removeMemberFromGroup(groupId: String, agentId: String) {
        if (agentId in _uiState.value.mutatingGroupMemberIds) return
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    mutatingGroupMemberIds = it.mutatingGroupMemberIds + agentId,
                    groupDetailErrorMessage = null,
                )
            }
            when (val res = httpClient.removeGroupMember(groupId, agentId)) {
                is ApiResult.Success -> {
                    refreshGroupsOnly()
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update { it.copy(groupDetailErrorMessage = formatGeneralError(res.error)) }
                    }
                }
            }
            _uiState.update { it.copy(mutatingGroupMemberIds = it.mutatingGroupMemberIds - agentId) }
        }
    }

    fun deleteGroup(group: GroupInfo) {
        if (_uiState.value.isDeletingGroup) return
        viewModelScope.launch {
            _uiState.update { it.copy(isDeletingGroup = true, groupDetailErrorMessage = null) }
            when (val res = httpClient.deleteGroup(group.id)) {
                is ApiResult.Success -> {
                    refreshGroupsOnly()
                    notifications?.showing(null)
                    _uiState.update {
                        it.copy(
                            isDeletingGroup = false,
                            showGroupDetailSheet = false,
                            groupDetailErrorMessage = null,
                            openChat = null,
                            threadMessages = emptyList(),
                            threadErrorMessage = null,
                            toastMessage = app.getString(R.string.groups_deleted_toast, group.displayName),
                        )
                    }
                }
                is ApiResult.Failure -> {
                    when (res.error) {
                        is ApiError.Unauthorized -> handleSessionExpired()
                        is ApiError.NotFound -> {
                            refreshGroupsOnly()
                            notifications?.showing(null)
                            _uiState.update {
                                it.copy(
                                    isDeletingGroup = false,
                                    showGroupDetailSheet = false,
                                    groupDetailErrorMessage = null,
                                    openChat = null,
                                    threadMessages = emptyList(),
                                    threadErrorMessage = null,
                                    toastMessage = app.getString(
                                        R.string.groups_already_deleted_toast,
                                        group.displayName,
                                    ),
                                )
                            }
                        }
                        else -> {
                            _uiState.update {
                                it.copy(
                                    isDeletingGroup = false,
                                    groupDetailErrorMessage = formatGeneralError(res.error),
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    private suspend fun refreshNamespaces() {
        when (val res = httpClient.fetchNamespaces()) {
            is ApiResult.Success -> _uiState.update { it.copy(namespaces = res.value) }
            is ApiResult.Failure -> if (res.error is ApiError.Unauthorized) handleSessionExpired()
        }
    }

    private suspend fun refreshGroupsOnly() {
        when (val grp = httpClient.fetchGroups()) {
            is ApiResult.Success -> _uiState.update { it.copy(groups = grp.value) }
            is ApiResult.Failure -> if (grp.error is ApiError.Unauthorized) handleSessionExpired()
        }
    }

    fun queueOpenChat(target: ChatTarget, initialDraft: String? = null) {
        pendingDeepLinkTab = null
        if (!initialDraft.isNullOrBlank()) {
            _uiState.update { state ->
                val existing = state.drafts[target.key]
                if (existing.isNullOrBlank()) {
                    state.copy(drafts = state.drafts + (target.key to initialDraft))
                } else {
                    state
                }
            }
        }
        if (_uiState.value.screen == AppScreen.Main) {
            openChat(target)
        } else {
            pendingDeepLinkChat = target
        }
    }

    fun queueSelectTabFromNotification(tab: MainTab, focusUnanswered: Boolean = false) {
        pendingDeepLinkChat = null
        pendingDeepLinkProposals = false
        if (focusUnanswered) {
            _uiState.update { it.copy(focusUnansweredSection = true) }
        }
        if (_uiState.value.screen == AppScreen.Main) {
            openTabFromNotification(tab)
        } else {
            pendingDeepLinkTab = tab
        }
    }

    fun consumeFocusUnansweredSection() {
        _uiState.update { it.copy(focusUnansweredSection = false) }
    }

    fun queueOpenProposalsFromNotification() {
        pendingDeepLinkChat = null
        pendingDeepLinkTab = null
        if (_uiState.value.screen == AppScreen.Main) {
            _uiState.update {
                it.copy(
                    selectedTab = MainTab.Agents,
                    hasChosenInitialTab = true,
                    openChat = null,
                    openApprovalId = null,
                    showStarredScreen = false,
                    showDevicesScreen = false,
                    showSettingsScreen = false,
                    showQuotasScreen = false,
                    record = RecordState(),
                    files = FilesState(),
                    groupOpen = GroupOpenState(),
                    showSessionsScreen = false,
                    showCreateGroupScreen = false,
                )
            }
            openProposals()
        } else {
            pendingDeepLinkProposals = true
        }
    }

    fun openTabFromNotification(tab: MainTab) {
        notifications?.showing(null)
        _uiState.update { SessionStateLogic.applyNotificationTabNavigation(it, tab) }
        if (tab == MainTab.Approvals) refreshApprovals()
        if (tab == MainTab.Chats) refreshChatsList()
        if (tab == MainTab.Agents) refreshAgents()
    }

    fun openChat(target: ChatTarget) {
        _uiState.update { SessionStateLogic.applyOpenChatNavigation(it, target) }
        if (isInForeground) notifications?.showing(target)
        if (target is ChatTarget.Agent) {
            refreshLaunchersSilently()
        }
        viewModelScope.launch {
            loadOpenChatThread(target, markRead = true)
        }
    }

    fun closeChat() {
        notifications?.showing(null)
        _uiState.update {
            it.copy(
                openChat = null,
                threadMessages = emptyList(),
                threadIsHistoryView = false,
                threadMoreBefore = false,
                threadMoreAfter = false,
                isLoadingThreadContext = false,
                highlightedMessageKey = null,
                threadErrorMessage = null,
                isLoadingThread = false,
                showGroupDetailSheet = false,
                showAgentDetailSheet = false,
            )
        }
    }

    fun openStarredMessages(filterChat: ChatTarget? = null) {
        _uiState.update {
            it.copy(
                showStarredScreen = true,
                starredFilterChat = filterChat,
                starredErrorMessage = null,
                isLoadingStarred = true,
            )
        }
        refreshStarredMessages()
    }

    fun closeStarredMessages() {
        _uiState.update {
            it.copy(
                showStarredScreen = false,
                starredErrorMessage = null,
            )
        }
    }

    fun selectStarredFilter(filterChat: ChatTarget?) {
        _uiState.update { it.copy(starredFilterChat = filterChat) }
    }

    fun openProposals() {
        _uiState.update {
            it.copy(
                showProposalsScreen = true,
                proposalActionErrorMessage = null,
            )
        }
        refreshProposals()
    }

    fun closeProposals() {
        _uiState.update {
            it.copy(
                showProposalsScreen = false,
                proposalActionErrorMessage = null,
            )
        }
    }

    fun dismissProposalActionError() {
        _uiState.update { it.copy(proposalActionErrorMessage = null) }
    }

    fun clearRoleSaveError() {
        _uiState.update { it.copy(roleSaveErrorMessage = null) }
    }

    fun refreshProposals() {
        viewModelScope.launch {
            loadNormsInternal()
            loadProposalsInternal(showLoading = true)
        }
    }

    fun refreshWaiting() {
        viewModelScope.launch {
            loadWaitingInternal()
        }
    }

    fun hideWaiting(alert: WaitingAlert) = actOnWaiting(
        alert,
        done = null,
        gone = null,
    ) { httpClient.hideWaiting(alert.id) }

    fun closeStoppedSession(alert: WaitingAlert) {
        val session = alert.session ?: return
        actOnWaiting(
            alert,
            done = R.string.waiting_session_closed,
            gone = R.string.waiting_session_gone,
        ) { httpClient.closeLauncherSession(session.launcher, session.name) }
    }

    /** One action at a time for each alert; on a 404 it was already over, and the list is asked again. */
    private fun actOnWaiting(
        alert: WaitingAlert,
        done: Int?,
        gone: Int?,
        act: suspend () -> ApiResult<Unit>,
    ) {
        if (alert.id in _uiState.value.busyWaitingIds) return
        _uiState.update { it.copy(busyWaitingIds = it.busyWaitingIds + alert.id) }
        viewModelScope.launch {
            val error = (act() as? ApiResult.Failure)?.error
            val over = error == null || error is ApiError.NotFound
            val message = when {
                error == null -> done?.let { app.getString(it) }
                error is ApiError.NotFound -> gone?.let { app.getString(it) }
                error is ApiError.Unauthorized -> null
                else -> formatGeneralError(error)
            }
            _uiState.update {
                it.copy(
                    busyWaitingIds = it.busyWaitingIds - alert.id,
                    waitingAlerts = if (over) it.waitingAlerts.filterNot { w -> w.id == alert.id } else it.waitingAlerts,
                    toastMessage = message ?: it.toastMessage,
                )
            }
            if (error is ApiError.Unauthorized) {
                handleSessionExpired()
                return@launch
            }
            if (over) runCatching { KoineNotificationHelper.cancelWaitingNotification(app, alert.id) }
            loadWaitingInternal()
        }
    }

    private suspend fun loadWaitingInternal() {
        val seq = waitingLoadSeq.incrementAndGet()
        when (val res = httpClient.fetchWaiting()) {
            is ApiResult.Success -> {
                if (waitingLoadSeq.get() != seq) return
                _uiState.update {
                    it.copy(
                        waitingAlerts = res.value.waiting,
                        waitingSupported = true,
                    )
                }
                // Which terminals can be opened is known from the launchers.
                if (res.value.waiting.isNotEmpty()) refreshLaunchersSilently()
            }
            is ApiResult.Failure -> {
                if (waitingLoadSeq.get() != seq) return
                when (res.error) {
                    is ApiError.Unauthorized -> handleSessionExpired()
                    // Older koined: hide silently, no error and no empty section.
                    is ApiError.NotFound -> {
                        _uiState.update {
                            it.copy(
                                waitingAlerts = emptyList(),
                                waitingSupported = false,
                            )
                        }
                    }
                    else -> Unit
                }
            }
        }
    }

    fun dismissUnansweredError() {
        _uiState.update { it.copy(unansweredActionErrorMessage = null) }
    }

    fun retryUnansweredConfirmation(item: UnansweredConfirmation) {
        if (item.id in _uiState.value.retryingUnansweredIds) return
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    retryingUnansweredIds = it.retryingUnansweredIds + item.id,
                    unansweredActionErrorMessage = null,
                )
            }
            when (val res = httpClient.retryUnanswered(item.id)) {
                is ApiResult.Success -> {
                    val agentName = _uiState.value.cards[item.agent]?.displayName
                        ?: item.agent.substringAfter(':', item.agent)
                    _uiState.update {
                        it.copy(
                            retryingUnansweredIds = it.retryingUnansweredIds - item.id,
                            unansweredActionErrorMessage = null,
                            toastMessage = app.getString(R.string.unanswered_toast_retried, agentName),
                        )
                    }
                    loadUnansweredInternal()
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(retryingUnansweredIds = it.retryingUnansweredIds - item.id) }
                    when (val err = res.error) {
                        is ApiError.Unauthorized -> handleSessionExpired()
                        is ApiError.Conflict -> {
                            _uiState.update { it.copy(unansweredActionErrorMessage = err.message) }
                            loadUnansweredInternal()
                        }
                        is ApiError.NotFound -> {
                            runCatching { KoineNotificationHelper.cancelUnansweredNotification(app, item.id) }
                            loadUnansweredInternal()
                        }
                        is ApiError.Network -> {
                            // Never claim retry wasn't requested; reload current state.
                            _uiState.update {
                                it.copy(
                                    unansweredActionErrorMessage = app.getString(
                                        R.string.unanswered_error_network_uncertain,
                                    ),
                                )
                            }
                            loadUnansweredInternal()
                        }
                        else -> {
                            _uiState.update {
                                it.copy(unansweredActionErrorMessage = formatGeneralError(err))
                            }
                            loadUnansweredInternal()
                        }
                    }
                }
            }
        }
    }

    fun dismissUnansweredConfirmation(item: UnansweredConfirmation) {
        if (item.id in _uiState.value.dismissingUnansweredIds) return
        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    dismissingUnansweredIds = it.dismissingUnansweredIds + item.id,
                    unansweredActionErrorMessage = null,
                )
            }
            when (val res = httpClient.dismissUnanswered(item.id)) {
                is ApiResult.Success -> {
                    runCatching { KoineNotificationHelper.cancelUnansweredNotification(app, item.id) }
                    _uiState.update {
                        it.copy(
                            dismissingUnansweredIds = it.dismissingUnansweredIds - item.id,
                            unansweredActionErrorMessage = null,
                        )
                    }
                    loadUnansweredInternal()
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(dismissingUnansweredIds = it.dismissingUnansweredIds - item.id) }
                    when (val err = res.error) {
                        is ApiError.Unauthorized -> handleSessionExpired()
                        is ApiError.NotFound -> {
                            runCatching { KoineNotificationHelper.cancelUnansweredNotification(app, item.id) }
                            loadUnansweredInternal()
                        }
                        else -> {
                            _uiState.update {
                                it.copy(unansweredActionErrorMessage = formatGeneralError(err))
                            }
                            loadUnansweredInternal()
                        }
                    }
                }
            }
        }
    }

    private suspend fun loadUnansweredInternal() {
        val seq = unansweredLoadSeq.incrementAndGet()
        when (val res = httpClient.fetchUnanswered()) {
            is ApiResult.Success -> {
                if (unansweredLoadSeq.get() != seq) return
                val list = res.value.unanswered
                runCatching {
                    KoineNotificationHelper.reconcileUnansweredNotifications(app, list.map { it.id }.toSet())
                }
                _uiState.update {
                    it.copy(
                        unansweredConfirmations = list,
                        unansweredTotal = res.value.total,
                        unansweredSupported = true,
                    )
                }
            }
            is ApiResult.Failure -> {
                if (unansweredLoadSeq.get() != seq) return
                when (res.error) {
                    is ApiError.Unauthorized -> handleSessionExpired()
                    // Older koined: hide silently, no error and no empty section.
                    is ApiError.NotFound -> {
                        _uiState.update {
                            it.copy(
                                unansweredConfirmations = emptyList(),
                                unansweredTotal = 0,
                                unansweredSupported = false,
                            )
                        }
                    }
                    else -> Unit
                }
            }
        }
    }

    fun approveProposal(
        proposal: Proposal,
        editedChanges: List<ProposalChange>?,
        onDone: (ProposalActionOutcome) -> Unit = {},
    ) {
        if (proposal.id in _uiState.value.decidingProposalIds) return
        if (editedChanges != null) {
            if (!ProposalLogic.canApproveEdited(editedChanges)) return
        } else {
            if (!ProposalLogic.canApproveAsIs(proposal)) return
        }

        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    decidingProposalIds = it.decidingProposalIds + proposal.id,
                    proposalActionErrorMessage = null,
                )
            }
            when (val res = httpClient.approveProposal(proposal.id, proposal.version, editedChanges)) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            decidingProposalIds = it.decidingProposalIds - proposal.id,
                            proposalActionErrorMessage = null,
                            toastMessage = app.getString(R.string.proposals_toast_approved),
                        )
                    }
                    onDone(ProposalActionOutcome.Success)
                    loadProposalsInternal(showLoading = false)
                    refreshGroupsOnly()
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(decidingProposalIds = it.decidingProposalIds - proposal.id) }
                    val outcome = handleProposalMutationError(res.error)
                    onDone(outcome)
                }
            }
        }
    }

    fun rejectProposal(
        proposal: Proposal,
        reason: String,
        onDone: (ProposalActionOutcome) -> Unit = {},
    ) {
        if (proposal.id in _uiState.value.decidingProposalIds) return
        if (!ProposalLogic.fitsRejectReason(reason)) return

        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    decidingProposalIds = it.decidingProposalIds + proposal.id,
                    proposalActionErrorMessage = null,
                )
            }
            when (val res = httpClient.rejectProposal(proposal.id, reason)) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            decidingProposalIds = it.decidingProposalIds - proposal.id,
                            proposalActionErrorMessage = null,
                            toastMessage = app.getString(R.string.proposals_toast_rejected),
                        )
                    }
                    onDone(ProposalActionOutcome.Success)
                    loadProposalsInternal(showLoading = false)
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(decidingProposalIds = it.decidingProposalIds - proposal.id) }
                    val outcome = handleProposalMutationError(res.error)
                    onDone(outcome)
                }
            }
        }
    }

    /**
     * Handles a proposal mutation error and reports whether it was a 409/404
     * conflict (so confirmation dialogs close while edit screen stays open to
     * preserve typed edits) or an inline error (network / 400 / other).
     */
    private suspend fun handleProposalMutationError(error: ApiError): ProposalActionOutcome {
        return when (error) {
            is ApiError.Unauthorized -> {
                handleSessionExpired()
                ProposalActionOutcome.ConflictOrNotFound
            }
            is ApiError.Conflict -> {
                _uiState.update {
                    it.copy(proposalActionErrorMessage = app.getString(R.string.proposals_error_conflict))
                }
                loadProposalsInternal(showLoading = false)
                ProposalActionOutcome.ConflictOrNotFound
            }
            is ApiError.NotFound -> {
                _uiState.update {
                    it.copy(proposalActionErrorMessage = app.getString(R.string.proposals_error_not_found))
                }
                loadProposalsInternal(showLoading = false)
                ProposalActionOutcome.ConflictOrNotFound
            }
            is ApiError.Network -> {
                // Never claim the action wasn't applied; reload and keep dialog open with error.
                _uiState.update {
                    it.copy(proposalActionErrorMessage = app.getString(R.string.proposals_error_network_uncertain))
                }
                loadProposalsInternal(showLoading = false)
                ProposalActionOutcome.InlineError
            }
            is ApiError.BadRequest -> {
                _uiState.update {
                    it.copy(
                        proposalActionErrorMessage = app.getString(
                            R.string.proposals_error_bad_request,
                            error.message,
                        ),
                    )
                }
                ProposalActionOutcome.InlineError
            }
            else -> {
                _uiState.update {
                    it.copy(proposalActionErrorMessage = formatGeneralError(error))
                }
                ProposalActionOutcome.InlineError
            }
        }
    }

    fun saveAgentRole(
        agentId: String,
        role: String,
        notify: Boolean,
        onSuccess: () -> Unit = {},
    ) {
        if (agentId in _uiState.value.savingRoleAgentIds) return
        if (!ProposalLogic.fitsChangeText("set_role", role)) return

        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    savingRoleAgentIds = it.savingRoleAgentIds + agentId,
                    roleSaveErrorMessage = null,
                )
            }
            when (val res = httpClient.setAgentRole(agentId, role, notify)) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            savingRoleAgentIds = it.savingRoleAgentIds - agentId,
                            roleSaveErrorMessage = null,
                            toastMessage = app.getString(R.string.roles_toast_saved),
                        )
                    }
                    onSuccess()
                    loadProposalsInternal(showLoading = false)
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(savingRoleAgentIds = it.savingRoleAgentIds - agentId) }
                    when (res.error) {
                        is ApiError.Unauthorized -> handleSessionExpired()
                        is ApiError.Network -> {
                            _uiState.update {
                                it.copy(
                                    roleSaveErrorMessage = app.getString(R.string.roles_error_network_uncertain),
                                )
                            }
                            loadProposalsInternal(showLoading = false)
                        }
                        else -> {
                            _uiState.update {
                                it.copy(roleSaveErrorMessage = formatGeneralError(res.error))
                            }
                        }
                    }
                }
            }
        }
    }

    fun openNorm(draft: NormDraft) {
        _uiState.update { it.copy(normDraft = draft, normNotice = null) }
    }

    fun closeNorm() {
        _uiState.update { it.copy(normDraft = null, normNotice = null) }
    }

    fun dismissNormNotice() {
        _uiState.update { it.copy(normNotice = null) }
    }

    fun changeNorms(change: NormChange) {
        val before = _uiState.value
        if (before.normBusy) return
        val undoing = change == before.normNotice?.undo
        _uiState.update { it.copy(normBusy = true, normNotice = null) }
        viewModelScope.launch {
            when (val res = httpClient.changeNorms(change)) {
                is ApiResult.Success -> {
                    val done = when {
                        undoing -> R.string.norms_toast_undone
                        change is NormChange.Add -> R.string.norms_toast_saved
                        change is NormChange.Reword -> R.string.norms_toast_changed
                        change is NormChange.Delete -> R.string.norms_toast_deleted
                        else -> R.string.norms_toast_kept
                    }
                    val undo = if (undoing) null else NormLogic.undoOf(change, before.norms, res.value)
                    _uiState.update {
                        it.copy(normBusy = false, normDraft = null, normNotice = NormNotice(app.getString(done), undo))
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                        return@launch
                    }
                    val why = when (res.error) {
                        // It may have been done: the list that is loaded next says so.
                        is ApiError.Network -> app.getString(R.string.norms_error_network)
                        is ApiError.Conflict -> app.getString(
                            if (change is NormChange.Keep) R.string.norms_error_keep else R.string.norms_error_conflict,
                        )
                        is ApiError.NotFound -> app.getString(R.string.norms_gone)
                        else -> formatGeneralError(res.error)
                    }
                    _uiState.update { it.copy(normBusy = false, normNotice = NormNotice(why, isError = true)) }
                }
            }
            loadNormsInternal()
        }
    }

    private suspend fun loadNormsInternal() {
        val seq = normsLoadSeq.incrementAndGet()
        val res = httpClient.fetchNorms()
        if (normsLoadSeq.get() != seq) return
        when (res) {
            is ApiResult.Success -> _uiState.update { it.copy(norms = res.value) }
            is ApiResult.Failure -> when (res.error) {
                is ApiError.Unauthorized -> handleSessionExpired()
                is ApiError.NotFound -> _uiState.update { it.copy(norms = null, normDraft = null) }
                // The ones already shown stay until the next load.
                else -> Unit
            }
        }
    }

    private suspend fun loadProposalsInternal(showLoading: Boolean) {
        val seq = proposalsLoadSeq.incrementAndGet()
        if (showLoading) {
            _uiState.update { it.copy(isLoadingProposals = true, proposalsErrorMessage = null) }
        }
        when (val res = httpClient.fetchProposals()) {
            is ApiResult.Success -> {
                if (proposalsLoadSeq.get() != seq) return
                _uiState.update {
                    it.copy(
                        proposalsOverview = res.value,
                        proposalsSupported = true,
                        isLoadingProposals = false,
                        proposalsErrorMessage = null,
                    )
                }
            }
            is ApiResult.Failure -> {
                if (proposalsLoadSeq.get() != seq) return
                when (res.error) {
                    is ApiError.Unauthorized -> {
                        _uiState.update { it.copy(isLoadingProposals = false) }
                        handleSessionExpired()
                    }
                    // Older koined: the feature is hidden, not an error.
                    is ApiError.NotFound -> {
                        _uiState.update {
                            it.copy(
                                proposalsOverview = null,
                                proposalsSupported = false,
                                isLoadingProposals = false,
                                proposalsErrorMessage = null,
                            )
                        }
                    }
                    else -> {
                        _uiState.update {
                            it.copy(
                                isLoadingProposals = false,
                                proposalsErrorMessage = formatGeneralError(res.error),
                            )
                        }
                    }
                }
            }
        }
    }

    fun refreshStarredMessages() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoadingStarred = true, starredErrorMessage = null) }
            when (val res = httpClient.fetchStarred()) {
                is ApiResult.Success -> {
                    _uiState.update {
                        it.copy(
                            starredMessages = res.value.messages,
                            starredLimit = res.value.limit,
                            isLoadingStarred = false,
                            starredErrorMessage = null,
                        )
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update {
                            it.copy(
                                isLoadingStarred = false,
                                starredErrorMessage = formatStarredError(res.error, isOpen = false),
                            )
                        }
                    }
                }
            }
        }
    }

    fun toggleStarMessage(message: ChatMessage) {
        val wantStar = !message.isStarred
        viewModelScope.launch {
            val res = if (wantStar) {
                httpClient.starMessage(message.peer, message.direction, message.id)
            } else {
                httpClient.unstarMessage(message.peer, message.direction, message.id)
            }
            when (res) {
                is ApiResult.Success -> {
                    val newStarredAt = if (wantStar) {
                        message.starredAt ?: Instant.now().toString()
                    } else {
                        null
                    }
                    val key = StarredLogic.messageKey(message)
                    val target = StarredLogic.messageChatTarget(message)
                    _uiState.update { state ->
                        val updatedThread = if (state.openChat?.key == target.key) {
                            state.threadMessages.map { m ->
                                if (StarredLogic.messageKey(m) == key) m.copy(starredAt = newStarredAt) else m
                            }
                        } else {
                            state.threadMessages
                        }
                        val updatedStarred = if (!wantStar) {
                            state.starredMessages.filterNot {
                                StarredLogic.messageChatTarget(it).key == target.key &&
                                    StarredLogic.messageKey(it) == key
                            }
                        } else {
                            state.starredMessages
                        }
                        state.copy(
                            threadMessages = updatedThread,
                            starredMessages = updatedStarred,
                            threadErrorMessage = null,
                            starredErrorMessage = null,
                            toastMessage = app.getString(
                                if (wantStar) R.string.starred_toast_added else R.string.starred_toast_removed,
                            ),
                        )
                    }
                    if (_uiState.value.showStarredScreen) {
                        refreshStarredMessages()
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        val errMsg = formatStarredError(res.error, isOpen = false)
                        _uiState.update { state ->
                            if (state.showStarredScreen) {
                                state.copy(starredErrorMessage = errMsg)
                            } else {
                                state.copy(threadErrorMessage = errMsg)
                            }
                        }
                        if (res.error is ApiError.NotFound && _uiState.value.showStarredScreen) {
                            refreshStarredMessages()
                        }
                    }
                }
            }
        }
    }

    /** All of a message's text: the starred list cuts the long ones. Null, and said, if it fails. */
    suspend fun wholeMessageText(message: ChatMessage): String? {
        if (!message.truncated) return message.text
        _uiState.update { it.copy(starredErrorMessage = null) }
        val error = when (val res = httpClient.fetchMessageContext(message.peer, message.direction, message.id)) {
            is ApiResult.Success -> {
                val key = StarredLogic.messageKey(message)
                val whole = res.value.messages.firstOrNull { StarredLogic.messageKey(it) == key && !it.truncated }
                if (whole != null) return whole.text
                ApiError.NotFound("")
            }
            is ApiResult.Failure -> res.error
        }
        if (error is ApiError.Unauthorized) {
            handleSessionExpired()
        } else {
            _uiState.update { it.copy(starredErrorMessage = formatStarredError(error, isOpen = true)) }
        }
        return null
    }

    fun openStarredMessageInChat(message: ChatMessage) {
        viewModelScope.launch {
            _uiState.update { it.copy(starredErrorMessage = null) }
            when (val res = httpClient.fetchMessageContext(message.peer, message.direction, message.id)) {
                is ApiResult.Success -> {
                    val ctx = res.value
                    val target = StarredLogic.messageChatTarget(message)
                    val key = StarredLogic.messageKey(message)
                    val groupKnown = target !is ChatTarget.Group ||
                        _uiState.value.groups.any { it.id == target.groupId }
                    if (!ctx.moreAfter && groupKnown) {
                        _uiState.update {
                            SessionStateLogic.applyOpenChatNavigation(it, target).copy(
                                highlightedMessageKey = key,
                            )
                        }
                        if (isInForeground) notifications?.showing(target)
                        loadOpenChatThread(target, markRead = true)
                    } else {
                        _uiState.update {
                            SessionStateLogic.applyOpenChatNavigation(it, target).copy(
                                threadMessages = ctx.messages,
                                threadAttachmentsEnabled = ctx.attachments,
                                threadIsHistoryView = true,
                                threadMoreBefore = ctx.moreBefore,
                                threadMoreAfter = ctx.moreAfter,
                                isLoadingThread = false,
                                highlightedMessageKey = key,
                            )
                        }
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update {
                            it.copy(starredErrorMessage = formatStarredError(res.error, isOpen = true))
                        }
                        if (res.error is ApiError.NotFound) {
                            refreshStarredMessages()
                        }
                    }
                }
            }
        }
    }

    fun loadMoreThreadContext(before: Boolean) {
        val state = _uiState.value
        if (!state.threadIsHistoryView || state.isLoadingThreadContext) return
        val edge = if (before) state.threadMessages.firstOrNull() else state.threadMessages.lastOrNull()
        if (edge == null) return
        val anchorKey = StarredLogic.messageKey(edge)

        viewModelScope.launch {
            _uiState.update { it.copy(isLoadingThreadContext = true, threadErrorMessage = null) }
            when (val res = httpClient.fetchMessageContext(edge.peer, edge.direction, edge.id)) {
                is ApiResult.Success -> {
                    val ctx = res.value
                    _uiState.update { cur ->
                        if (!cur.threadIsHistoryView) return@update cur
                        val merged = StarredLogic.mergeContextWindow(
                            current = cur.threadMessages,
                            contextMessages = ctx.messages,
                            anchorKey = anchorKey,
                            before = before,
                        )
                        cur.copy(
                            threadMessages = merged,
                            threadMoreBefore = if (before) ctx.moreBefore else cur.threadMoreBefore,
                            threadMoreAfter = if (!before) ctx.moreAfter else cur.threadMoreAfter,
                            isLoadingThreadContext = false,
                        )
                    }
                }
                is ApiResult.Failure -> {
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update {
                            it.copy(
                                isLoadingThreadContext = false,
                                threadErrorMessage = formatStarredError(res.error, isOpen = true),
                            )
                        }
                    }
                }
            }
        }
    }

    fun returnToLatestMessages() {
        val target = _uiState.value.openChat ?: return
        _uiState.update {
            it.copy(
                threadIsHistoryView = false,
                threadMoreBefore = false,
                threadMoreAfter = false,
                isLoadingThreadContext = false,
                highlightedMessageKey = null,
                threadErrorMessage = null,
            )
        }
        viewModelScope.launch {
            loadOpenChatThread(target, markRead = true)
        }
    }

    private fun syncOpenChatStars() {
        val target = _uiState.value.openChat ?: return
        viewModelScope.launch {
            when (val res = httpClient.fetchStarred(target.favoriteKind, target.favoriteId)) {
                is ApiResult.Success -> {
                    _uiState.update { state ->
                        if (state.openChat?.key != target.key) return@update state
                        state.copy(
                            threadMessages = StarredLogic.syncStars(state.threadMessages, res.value.messages),
                        )
                    }
                }
                is ApiResult.Failure -> Unit
            }
        }
    }

    private fun formatStarredError(error: ApiError, isOpen: Boolean): String {
        return when (error) {
            is ApiError.Network,
            is ApiError.BrokerUnavailable,
            -> app.getString(R.string.starred_error_offline)
            is ApiError.NotFound -> app.getString(R.string.starred_error_not_found)
            is ApiError.Conflict -> app.getString(R.string.starred_error_limit, _uiState.value.starredLimit)
            else -> app.getString(
                if (isOpen) R.string.starred_error_open else R.string.starred_error_generic,
                formatGeneralError(error),
            )
        }
    }

    fun refreshOpenChat() {
        val state = _uiState.value
        val target = state.openChat ?: return
        if (state.threadIsHistoryView) {
            returnToLatestMessages()
        } else {
            viewModelScope.launch {
                loadOpenChatThread(target, markRead = true)
            }
        }
    }

    fun onDraftChange(target: ChatTarget, text: String) {
        _uiState.update { state ->
            state.copy(
                drafts = state.drafts + (target.key to text),
                threadErrorMessage = null,
            )
        }
    }

    fun addAttachmentFromUri(target: ChatTarget, uri: Uri) {
        viewModelScope.launch {
            val readResult = withContext(Dispatchers.IO) {
                runCatching {
                    val resolver = app.contentResolver
                    var name = "attachment"
                    var reportedSize = -1L
                    resolver.query(
                        uri,
                        arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                        null,
                        null,
                        null,
                    )?.use { c ->
                        if (c.moveToFirst()) {
                            val nameIdx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            if (nameIdx >= 0) name = c.getString(nameIdx) ?: name
                            val sizeIdx = c.getColumnIndex(OpenableColumns.SIZE)
                            if (sizeIdx >= 0 && !c.isNull(sizeIdx)) reportedSize = c.getLong(sizeIdx)
                        }
                    }
                    if (reportedSize > MAX_ATTACHMENT_BYTES) {
                        return@runCatching AttachmentReadResult.TooLarge
                    }
                    val mime = resolver.getType(uri) ?: "application/octet-stream"
                    val bytes = resolver.openInputStream(uri)?.use { input ->
                        val out = ByteArrayOutputStream()
                        val buf = ByteArray(16 * 1024)
                        var total = 0L
                        while (true) {
                            val n = input.read(buf)
                            if (n < 0) break
                            total += n
                            if (total > MAX_ATTACHMENT_BYTES) {
                                return@runCatching AttachmentReadResult.TooLarge
                            }
                            out.write(buf, 0, n)
                        }
                        out.toByteArray()
                    } ?: ByteArray(0)
                    AttachmentReadResult.Loaded(
                        PendingAttachment(
                            uriString = uri.toString(),
                            name = name,
                            mimeType = mime,
                            bytes = bytes,
                        ),
                    )
                }.getOrNull()
            } ?: return@launch

            when (readResult) {
                AttachmentReadResult.TooLarge -> {
                    _uiState.update {
                        it.copy(threadErrorMessage = app.getString(R.string.chats_file_too_large))
                    }
                }
                is AttachmentReadResult.Loaded -> {
                    _uiState.update { state ->
                        val current = state.pendingAttachments[target.key].orEmpty()
                        if (current.size >= KoineHttpClient.MAX_ATTACHMENTS) return@update state
                        state.copy(
                            pendingAttachments = state.pendingAttachments + (target.key to (current + readResult.attachment)),
                            threadErrorMessage = null,
                        )
                    }
                }
            }
        }
    }

    fun removePendingAttachment(target: ChatTarget, uriString: String) {
        _uiState.update { state ->
            val updated = state.pendingAttachments[target.key].orEmpty().filterNot { it.uriString == uriString }
            state.copy(pendingAttachments = state.pendingAttachments + (target.key to updated))
        }
    }

    fun sendCurrentMessage() {
        val state = _uiState.value
        val target = state.openChat ?: return
        val text = state.drafts[target.key].orEmpty()
        val attachments = state.pendingAttachments[target.key].orEmpty()
        if (text.isBlank() && attachments.isEmpty()) return

        // Clear draft & pending attachments optimistically into the send call;
        // if sending fails, keep it in failedMessages for explicit manual Retry (never auto-retry!).
        _uiState.update {
            it.copy(
                drafts = it.drafts - target.key,
                pendingAttachments = it.pendingAttachments - target.key,
                isSendingMessage = true,
                threadErrorMessage = null,
            )
        }

        val sendJob = viewModelScope.launch {
            performSend(target = target, text = text, attachments = attachments)
        }
        val entry = InFlightSend(job = sendJob, targetKey = target.key, text = text)
        inFlightSends.add(entry)
        sendJob.invokeOnCompletion { inFlightSends.remove(entry) }
    }

    fun retryFailedMessage(failed: FailedOutgoingMessage) {
        _uiState.update { state ->
            val remaining = state.failedMessages[failed.target.key].orEmpty().filterNot { it.localId == failed.localId }
            state.copy(
                failedMessages = state.failedMessages + (failed.target.key to remaining),
                isSendingMessage = true,
                threadErrorMessage = null,
            )
        }
        val sendJob = viewModelScope.launch {
            performSend(target = failed.target, text = failed.text, attachments = failed.attachments)
        }
        val entry = InFlightSend(job = sendJob, targetKey = failed.target.key, text = failed.text)
        inFlightSends.add(entry)
        sendJob.invokeOnCompletion { inFlightSends.remove(entry) }
    }

    fun discardFailedMessage(target: ChatTarget, localId: String) {
        _uiState.update { state ->
            val remaining = state.failedMessages[target.key].orEmpty().filterNot { it.localId == localId }
            state.copy(failedMessages = state.failedMessages + (target.key to remaining))
        }
    }

    fun downloadAttachment(attachment: MessageAttachment) {
        viewModelScope.launch {
            val safeName = attachment.name
                .replace(Regex("[^a-zA-Z0-9._-]"), "_")
                .ifBlank { "attachment" }
            val tempFile = File(app.cacheDir, "attachments/${UUID.randomUUID()}_$safeName")
            when (val res = httpClient.downloadAttachment(attachment.key, tempFile)) {
                is ApiResult.Success -> {
                    val saved = withContext(Dispatchers.IO) {
                        saveToDownloadsMediaStore(tempFile, safeName)
                    }
                    tempFile.delete()
                    if (saved != null) {
                        val (contentUri, displayName, mimeType) = saved
                        _uiState.update {
                            it.copy(
                                toastMessage = app.getString(
                                    R.string.chats_attachment_saved_downloads,
                                    displayName,
                                ),
                            )
                        }
                        if (!isBlockedAutoOpenAttachment(displayName, mimeType)) {
                            runCatching {
                                val viewIntent = Intent(Intent.ACTION_VIEW).apply {
                                    setDataAndType(contentUri, mimeType)
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                                }
                                app.startActivity(viewIntent)
                            }
                        }
                    } else {
                        _uiState.update {
                            it.copy(threadErrorMessage = app.getString(R.string.error_generic, "Downloads"))
                        }
                    }
                }
                is ApiResult.Failure -> {
                    tempFile.delete()
                    if (res.error is ApiError.Unauthorized) {
                        handleSessionExpired()
                    } else {
                        _uiState.update { it.copy(threadErrorMessage = formatGeneralError(res.error)) }
                    }
                }
            }
        }
    }

    private fun saveToDownloadsMediaStore(
        sourceFile: File,
        requestedName: String,
    ): Triple<Uri, String, String>? {
        val ext = requestedName.substringAfterLast('.', "").lowercase()
        val mimeType = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
            ?: "application/octet-stream"
        val resolver = app.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, requestedName)
            put(MediaStore.Downloads.MIME_TYPE, mimeType)
            put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Koine")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return null
        return try {
            resolver.openOutputStream(uri)?.use { out ->
                sourceFile.inputStream().use { input -> input.copyTo(out) }
            } ?: throw IllegalStateException("Could not open MediaStore output stream")
            val ready = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
            resolver.update(uri, ready, null, null)
            var actualName = requestedName
            resolver.query(uri, arrayOf(MediaStore.Downloads.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val idx = c.getColumnIndex(MediaStore.Downloads.DISPLAY_NAME)
                    if (idx >= 0) actualName = c.getString(idx) ?: requestedName
                }
            }
            Triple(uri, actualName, mimeType)
        } catch (_: Exception) {
            resolver.delete(uri, null, null)
            null
        }
    }

    fun logout() {
        frequent.reset()
        record.reset()
        files.reset()
        groupOpen.reset()
        pictures.reset()
        waker.reset()
        TerminalData.clear(app)
        management.reset()
        stopLiveLoops()
        cancelAndResetChatSync()
        viewModelScope.launch {
            httpClient.logout()
            val showOffline = settingsStore?.loadShowOfflineAgents() ?: _uiState.value.showOfflineAgents
            val speed = ReadAloud.loadSpeed(app)
            _uiState.update {
                SessionStateLogic.buildLoggedOutState(
                    lastServerUrl = httpClient.lastServerUrl(),
                    hasEnrolledBiometricDevice = biometricStore.hasEnrolledDevice(),
                    showOfflineAgents = showOffline,
                    readAloudSpeed = speed,
                )
            }
        }
    }

    private suspend fun performSend(
        target: ChatTarget,
        text: String,
        attachments: List<PendingAttachment>,
    ) {
        val sendGeneration = chatSync.sessionGeneration
        when (target) {
            is ChatTarget.Agent -> {
                when (val res = httpClient.sendAgentMessage(target.identity, text, attachments)) {
                    is ApiResult.Success -> {
                        if (sendGeneration != chatSync.sessionGeneration) return
                        val sentMsg = res.value
                        chatSync = ChatSyncLogic.recordAgentMessage(
                            state = chatSync,
                            sessionGeneration = sendGeneration,
                            peer = target.identity,
                            at = sentMsg.at.ifBlank { Instant.now().toString() },
                            text = sentMsg.text,
                            direction = "sent",
                            from = "operator",
                            filesCount = sentMsg.attachments.size,
                            incrementUnread = false,
                        )
                        var exitHistoryView = false
                        _uiState.update { state ->
                            if (state.openChat == target && state.threadIsHistoryView) {
                                exitHistoryView = true
                                state.copy(
                                    agentSummaries = chatSync.agentSummaries,
                                    isSendingMessage = false,
                                )
                            } else {
                                val updated = if (state.openChat == target) {
                                    ChatLogic.mergeMessage(state.threadMessages, sentMsg, isGroup = false)
                                } else {
                                    state.threadMessages
                                }
                                state.copy(
                                    threadMessages = updated,
                                    agentSummaries = chatSync.agentSummaries,
                                    isSendingMessage = false,
                                )
                            }
                        }
                        if (exitHistoryView) {
                            returnToLatestMessages()
                        }
                    }
                    is ApiResult.Failure -> {
                        if (sendGeneration != chatSync.sessionGeneration) return
                        handleSendFailure(target, text, attachments, res.error)
                    }
                }
            }

            is ChatTarget.Group -> {
                val group = _uiState.value.groups.find { it.id == target.groupId }
                val toMembers = if (group != null) {
                    ChatLogic.mentionedMembers(group, _uiState.value.cards, text)
                } else {
                    emptyList()
                }
                when (val res = httpClient.sendGroupMessage(target.groupId, text, attachments, toMembers)) {
                    is ApiResult.Success -> {
                        if (sendGeneration != chatSync.sessionGeneration) return
                        val firstSent = res.value.sent.firstOrNull()
                        val mergedSent = firstSent?.copy(
                            id = res.value.messageId,
                            peers = res.value.sent.map { it.peer.substringAfter(':', it.peer) }.distinct(),
                        )
                        chatSync = ChatSyncLogic.recordGroupMessage(
                            state = chatSync,
                            sessionGeneration = sendGeneration,
                            namespace = target.namespace,
                            name = target.name,
                            at = mergedSent?.at?.ifBlank { Instant.now().toString() } ?: Instant.now().toString(),
                            text = text,
                            direction = "sent",
                            from = "operator",
                            filesCount = attachments.size,
                            incrementUnread = false,
                        )
                        var exitHistoryView = false
                        _uiState.update { state ->
                            if (state.openChat == target && state.threadIsHistoryView) {
                                exitHistoryView = true
                                state.copy(
                                    groupSummaries = chatSync.groupSummaries,
                                    isSendingMessage = false,
                                )
                            } else {
                                val updated = if (state.openChat == target && mergedSent != null) {
                                    ChatLogic.mergeMessage(state.threadMessages, mergedSent, isGroup = true)
                                } else {
                                    state.threadMessages
                                }
                                state.copy(
                                    threadMessages = updated,
                                    groupSummaries = chatSync.groupSummaries,
                                    isSendingMessage = false,
                                )
                            }
                        }
                        if (exitHistoryView) {
                            returnToLatestMessages()
                        }
                    }
                    is ApiResult.Failure -> {
                        if (sendGeneration != chatSync.sessionGeneration) return
                        handleSendFailure(target, text, attachments, res.error)
                    }
                }
            }
        }
    }

    private fun handleSendFailure(
        target: ChatTarget,
        text: String,
        attachments: List<PendingAttachment>,
        error: ApiError,
    ) {
        if (error is ApiError.Unauthorized) {
            // Do not write drafts here: handleSessionExpired() recovers active inFlightSends
            // without duplicating text or overwriting any newer draft typed while sending.
            _uiState.update { it.copy(isSendingMessage = false) }
            handleSessionExpired()
            return
        }

        val errMsg = when (error) {
            is ApiError.PayloadTooLarge -> app.getString(R.string.chats_file_too_large)
            is ApiError.Conflict -> error.message.ifBlank { app.getString(R.string.chats_offline_banner) }
            else -> formatGeneralError(error)
        }
        val failed = FailedOutgoingMessage(
            localId = UUID.randomUUID().toString(),
            target = target,
            text = text,
            attachments = attachments,
            errorMessage = errMsg,
            createdAtIso = Instant.now().toString(),
        )
        _uiState.update { state ->
            val list = state.failedMessages[target.key].orEmpty() + failed
            state.copy(
                failedMessages = state.failedMessages + (target.key to list),
                isSendingMessage = false,
            )
        }
    }

    private fun enterAuthenticated(session: ActiveSession, offerBiometric: Boolean = false) {
        _uiState.update {
            it.copy(
                screen = AppScreen.Main,
                session = session,
                loginState = LoginUiState(
                    serverUrl = session.serverUrl,
                    canBiometricSignIn = biometricStore.hasEnrolledDevice(),
                ),
                isLoadingApprovals = true,
                isLoadingChats = true,
                showBiometricOffer = offerBiometric,
                errorMessage = null,
            )
        }
        viewModelScope.launch {
            fetchApprovalsInternal(showLoadingIfEmpty = true)
            fetchConversationsAndGroups(showLoadingIfEmpty = true)
            refreshAdminAgents()
            loadProposalsInternal(showLoading = false)
            loadNormsInternal()
            loadWaitingInternal()
            loadUnansweredInternal()
            pendingDeepLinkChat?.let { target ->
                pendingDeepLinkChat = null
                openChat(target)
            } ?: if (pendingDeepLinkProposals) {
                pendingDeepLinkProposals = false
                queueOpenProposalsFromNotification()
            } else {
                pendingDeepLinkTab?.let { tab ->
                    pendingDeepLinkTab = null
                    openTabFromNotification(tab)
                }
            }
        }
        if (isInForeground) {
            startLiveLoops()
        }
    }

    private fun startLiveLoops() {
        if (sseJob == null) {
            _uiState.update { it.copy(connectionIndicator = ConnectionIndicator.Reconnecting) }
            sseJob = viewModelScope.launch {
                sseClient.streamEvents(
                    sessionProvider = { httpClient.currentSession() },
                    onUnauthorizedOrClosed = {
                        when (val refreshed = httpClient.refreshSession()) {
                            is ApiResult.Success -> true
                            is ApiResult.Failure -> {
                                if (refreshed.error is ApiError.Unauthorized) {
                                    handleSessionExpired()
                                    false
                                } else {
                                    true
                                }
                            }
                        }
                    },
                ).collect { event ->
                    handleSseEvent(event)
                }
            }
        }

        if (approvalRefreshJob == null) {
            approvalRefreshJob = viewModelScope.launch {
                while (isActive) {
                    delay(APPROVAL_REFRESH_INTERVAL_MS)
                    fetchApprovalsInternal(showLoadingIfEmpty = false)
                }
            }
        }
    }

    private fun stopLiveLoops() {
        sseJob?.cancel()
        sseJob = null
        approvalRefreshJob?.cancel()
        approvalRefreshJob = null
    }

    internal fun handleSseEvent(event: SseEvent) {
        when (event) {
            SseEvent.Connected -> {
                _uiState.update { it.copy(connectionIndicator = ConnectionIndicator.Live) }
                // Contract section 3: on every reconnect reload GET /conversations and the open chat.
                // In history view, keep the historical window intact and only resync stars.
                frequent.load()
                pictures.load()
                management.refreshUnseen()
                viewModelScope.launch {
                    fetchConversationsAndGroups(showLoadingIfEmpty = false)
                    loadProposalsInternal(showLoading = false)
                    loadNormsInternal()
                    loadWaitingInternal()
                    loadUnansweredInternal()
                    val cur = _uiState.value
                    val open = cur.openChat
                    if (open != null) {
                        if (cur.threadIsHistoryView) {
                            syncOpenChatStars()
                        } else {
                            loadOpenChatThread(open, markRead = false)
                        }
                    }
                }
            }
            is SseEvent.Disconnected -> {
                _uiState.update { it.copy(connectionIndicator = ConnectionIndicator.Reconnecting) }
            }
            is SseEvent.Snapshot -> {
                val map = event.cards.associateBy { it.identity }
                (app as? KoineApplication)?.cachedCards = map
                _uiState.update { it.copy(cards = map) }
                reevaluatePendingSessionOpen()
                refreshLaunchersSilently()
            }
            is SseEvent.CardUpdated -> {
                if (_uiState.value.selectedTab == MainTab.Agents) frequent.loadSoon()
                _uiState.update { state ->
                    val updated = state.cards + (event.card.identity to event.card)
                    (app as? KoineApplication)?.cachedCards = updated
                    state.copy(cards = updated)
                }
                reevaluatePendingSessionOpen()
                // Which sessions are open says who is asleep.
                if (event.card.kind == "launcher" || (event.card.kind == "opencode" && !event.card.online)) {
                    refreshLaunchersSilently()
                }
            }
            is SseEvent.CardRemoved -> {
                if (_uiState.value.selectedTab == MainTab.Agents) frequent.loadSoon()
                val wasLauncher = _uiState.value.cards[event.id]?.kind == "launcher"
                _uiState.update { state ->
                    val updated = state.cards - event.id
                    (app as? KoineApplication)?.cachedCards = updated
                    state.copy(cards = updated)
                }
                reevaluatePendingSessionOpen()
                if (_uiState.value.showAgentDetailSheet && wasLauncher) {
                    refreshLaunchersSilently()
                }
            }
            is SseEvent.Approvals -> {
                updateApprovalsList(event.items)
            }
            is SseEvent.HostLabels -> {
                val labels = event.labels.associate { it.host to it.label }
                _uiState.update { it.copy(hostLabels = labels) }
            }
            is SseEvent.Favorites -> {
                chatSync = ChatSyncLogic.applySseFavorites(chatSync, event.items)
                publishChatSyncState()
            }
            is SseEvent.StarredChanged -> {
                val change = event.change
                if (change.reload) {
                    syncOpenChatStars()
                    if (_uiState.value.showStarredScreen) {
                        refreshStarredMessages()
                    }
                } else {
                    _uiState.update { state ->
                        val open = state.openChat ?: return@update state
                        state.copy(
                            threadMessages = StarredLogic.applyStarChange(state.threadMessages, open, change),
                        )
                    }
                    if (_uiState.value.showStarredScreen) {
                        refreshStarredMessages()
                    }
                }
            }
            SseEvent.ProposalsChanged -> {
                viewModelScope.launch { loadProposalsInternal(showLoading = false) }
            }
            SseEvent.QuestionsChanged -> syncQuestions()
            SseEvent.NormsChanged -> {
                viewModelScope.launch {
                    loadNormsInternal()
                    // A proposal shows the norms its group has now.
                    loadProposalsInternal(showLoading = false)
                }
            }
            SseEvent.WaitingChanged -> {
                viewModelScope.launch { loadWaitingInternal() }
            }
            SseEvent.ConfirmationsChanged -> {
                record.loadSoon()
                management.refreshUnseen()
                viewModelScope.launch { loadUnansweredInternal() }
            }
            is SseEvent.Message -> {
                frequent.onMessage(event.message)
                groupOpen.onMessage(event.message)
                waker.onMessage(event.message)
                val pending = pendingSessionOpen
                if (pending != null &&
                    event.message.direction == "received" &&
                    event.message.inReplyTo == pending.commandMessageId
                ) {
                    lastLauncherReply = event.message
                    reevaluatePendingSessionOpen()
                }
                handleIncomingSseMessage(event.message)
            }
        }
    }

    /** A question was answered or put away, here or elsewhere. */
    private fun syncQuestions() {
        viewModelScope.launch { fetchConversationsAndGroups(showLoadingIfEmpty = false) }
        val target = _uiState.value.openChat ?: return
        viewModelScope.launch {
            val result = when (target) {
                is ChatTarget.Agent -> httpClient.fetchAgentConversation(target.identity)
                is ChatTarget.Group -> httpClient.fetchGroupConversation(target.groupId)
            }
            // Only their marks: what is being read stays where it is, older messages included.
            val messages = (result as? ApiResult.Success)?.value?.messages ?: return@launch
            val questions = messages.associate { StarredLogic.messageKey(it) to it.question }
            _uiState.update { state ->
                if (state.openChat != target) return@update state
                state.copy(
                    threadMessages = state.threadMessages.map { m ->
                        val now = questions[StarredLogic.messageKey(m)]
                        if (now == null || now == m.question) m else m.copy(question = now)
                    },
                )
            }
        }
    }

    fun putQuestionAway(message: ChatMessage) {
        viewModelScope.launch {
            val error = (httpClient.putQuestionAway(message.peer, message.id) as? ApiResult.Failure)?.error
            when (error) {
                null, is ApiError.NotFound -> {
                    val key = StarredLogic.messageKey(message)
                    _uiState.update { state ->
                        state.copy(
                            threadMessages = state.threadMessages.map {
                                if (StarredLogic.messageKey(it) == key) it.copy(question = false) else it
                            },
                        )
                    }
                }
                is ApiError.Unauthorized -> {
                    handleSessionExpired()
                    return@launch
                }
                else -> _uiState.update { it.copy(threadErrorMessage = formatGeneralError(error)) }
            }
            syncQuestions()
        }
    }

    private fun handleIncomingSseMessage(msg: ChatMessage) {
        val state = _uiState.value
        val resolvedGroup = ChatSyncLogic.resolveGroupIdentity(msg)
        val open = state.openChat
        val direction = if (msg.isSent) "sent" else "received"
        val senderId = if (msg.isSent) {
            "operator"
        } else {
            msg.from.substringAfter(':', msg.from)
        }

        if (resolvedGroup != null) {
            val (groupNs, groupName) = resolvedGroup
            val fullGroupId = "$groupNs:$groupName"
            val isOpen = open is ChatTarget.Group && open.groupId == fullGroupId && !state.threadIsHistoryView
            val incrementUnread = !isOpen && ChatLogic.countsAsUnread(msg)

            chatSync = ChatSyncLogic.recordGroupMessage(
                state = chatSync,
                namespace = groupNs,
                name = groupName,
                at = msg.at,
                text = msg.text,
                direction = direction,
                from = senderId,
                filesCount = msg.attachments.size,
                incrementUnread = incrementUnread,
            )
            recordIfQuestion(msg, "group:$fullGroupId", senderId)
            _uiState.update { cur ->
                val updatedThread = if (isOpen) {
                    ChatLogic.mergeMessage(cur.threadMessages, msg, isGroup = true)
                } else {
                    cur.threadMessages
                }
                cur.copy(threadMessages = updatedThread, groupSummaries = chatSync.groupSummaries)
            }
            if (isOpen && ChatLogic.countsAsUnread(msg)) {
                viewModelScope.launch { httpClient.markGroupConversationRead((open as ChatTarget.Group).groupId) }
            }
        } else {
            val isOpen = open is ChatTarget.Agent && ChatLogic.belongsToAgentChat(msg, open.identity) && !state.threadIsHistoryView
            val incrementUnread = !isOpen && ChatLogic.countsAsUnread(msg)

            chatSync = ChatSyncLogic.recordAgentMessage(
                state = chatSync,
                peer = msg.peer,
                at = msg.at,
                text = msg.text,
                direction = direction,
                from = senderId,
                filesCount = msg.attachments.size,
                incrementUnread = incrementUnread,
            )
            recordIfQuestion(msg, "agent:${msg.peer}", senderId)
            _uiState.update { cur ->
                val updatedThread = if (isOpen) {
                    ChatLogic.mergeMessage(cur.threadMessages, msg, isGroup = false)
                } else {
                    cur.threadMessages
                }
                cur.copy(threadMessages = updatedThread, agentSummaries = chatSync.agentSummaries)
            }
            if (isOpen && ChatLogic.countsAsUnread(msg)) {
                viewModelScope.launch { httpClient.markAgentConversationRead((open as ChatTarget.Agent).identity) }
            }
        }
    }

    private fun recordIfQuestion(msg: ChatMessage, chatKey: String, from: String) {
        if (!msg.question || msg.isSent) return
        chatSync = ChatSyncLogic.recordQuestion(chatSync, chatKey, AskedQuestion(at = msg.at, from = from, text = msg.text))
    }

    private fun publishChatSyncState() {
        _uiState.update {
            it.copy(
                agentSummaries = chatSync.agentSummaries,
                groupSummaries = chatSync.groupSummaries,
                favoritesSupported = chatSync.favoritesSupported,
                favorites = chatSync.visibleFavorites,
            )
        }
    }

    private fun cancelAndResetChatSync(preserveInFlightDrafts: Boolean = false): Map<String, String> {
        val toCancelFavs = favoriteJobs.toList()
        favoriteJobs.clear()
        toCancelFavs.forEach { it.cancel() }

        val activeSends = inFlightSends.toList()
        inFlightSends.clear()
        val recoveredDrafts = if (preserveInFlightDrafts) {
            val map = LinkedHashMap<String, String>()
            for (send in activeSends) {
                if (send.text.isNotBlank()) {
                    val prev = map[send.targetKey]
                    map[send.targetKey] = if (prev.isNullOrBlank()) send.text else "$prev\n${send.text}"
                }
            }
            map
        } else {
            emptyMap()
        }
        activeSends.forEach { it.job.cancel() }

        ReadAloud.stop()
        notifications?.clear()
        chatSync = ChatSyncLogic.resetForSessionEnd(chatSync)
        return recoveredDrafts
    }

    private suspend fun fetchConversationsAndGroups(showLoadingIfEmpty: Boolean) {
        if (showLoadingIfEmpty && _uiState.value.agentSummaries.isEmpty() && _uiState.value.groups.isEmpty()) {
            _uiState.update { it.copy(isLoadingChats = true) }
        }
        val (nextSync, fetchToken) = ChatSyncLogic.beginConversationsFetch(chatSync)
        chatSync = nextSync

        val request = notifications?.beginFetch()
        when (val conv = httpClient.fetchConversationsActivity()) {
            is ApiResult.Success -> {
                chatSync = ChatSyncLogic.applyConversationsResponse(chatSync, fetchToken, conv.value)
                if (request != null && chatSync.lastAppliedConversationsSeq == fetchToken.requestSeq &&
                    chatSync.sessionGeneration == fetchToken.sessionGeneration
                ) {
                    notifications?.reconcile(
                        request,
                        ConversationsActivityResponse(
                            agents = chatSync.agentSummaries,
                            groups = chatSync.groupSummaries,
                        ),
                        push = false,
                    )
                }
                _uiState.update {
                    it.copy(
                        agentSummaries = chatSync.agentSummaries,
                        groupSummaries = chatSync.groupSummaries,
                        favoritesSupported = chatSync.favoritesSupported,
                        favorites = chatSync.visibleFavorites,
                        isLoadingChats = false,
                    )
                }
            }
            is ApiResult.Failure -> {
                _uiState.update { it.copy(isLoadingChats = false) }
                if (conv.error is ApiError.Unauthorized) handleSessionExpired()
            }
        }
        when (val grp = httpClient.fetchGroups()) {
            is ApiResult.Success -> _uiState.update { it.copy(groups = grp.value) }
            is ApiResult.Failure -> if (grp.error is ApiError.Unauthorized) handleSessionExpired()
        }
    }

    private suspend fun loadOpenChatThread(target: ChatTarget, markRead: Boolean) {
        val result = when (target) {
            is ChatTarget.Agent -> httpClient.fetchAgentConversation(target.identity)
            is ChatTarget.Group -> httpClient.fetchGroupConversation(target.groupId)
        }
        when (result) {
            is ApiResult.Success -> {
                val curState = _uiState.value
                if (curState.openChat == target && !curState.threadIsHistoryView) {
                    val isGroup = target is ChatTarget.Group
                    val deduped = result.value.messages.fold(emptyList<ChatMessage>()) { acc, m ->
                        ChatLogic.mergeMessage(acc, m, isGroup = isGroup)
                    }
                    _uiState.update {
                        if (it.openChat != target || it.threadIsHistoryView) return@update it
                        it.copy(
                            threadMessages = deduped,
                            threadAttachmentsEnabled = result.value.attachments,
                            isLoadingThread = false,
                            threadErrorMessage = null,
                        )
                    }
                    if (markRead) {
                        val generation = chatSync.sessionGeneration
                        when (target) {
                            is ChatTarget.Agent -> {
                                val result = httpClient.markAgentConversationRead(target.identity)
                                if (generation != chatSync.sessionGeneration) return
                                if (result is ApiResult.Success) notifications?.read(target)
                                chatSync = ChatSyncLogic.markAgentRead(chatSync, target.identity)
                                _uiState.update { st -> st.copy(agentSummaries = chatSync.agentSummaries) }
                            }
                            is ChatTarget.Group -> {
                                val result = httpClient.markGroupConversationRead(target.groupId)
                                if (generation != chatSync.sessionGeneration) return
                                if (result is ApiResult.Success) notifications?.read(target)
                                chatSync = ChatSyncLogic.markGroupRead(chatSync, target.groupId)
                                _uiState.update { st -> st.copy(groupSummaries = chatSync.groupSummaries) }
                            }
                        }
                    }
                }
            }
            is ApiResult.Failure -> {
                if (result.error is ApiError.Unauthorized) {
                    handleSessionExpired()
                } else {
                    _uiState.update {
                        it.copy(
                            isLoadingThread = false,
                            threadErrorMessage = formatGeneralError(result.error),
                        )
                    }
                }
            }
        }
    }

    private suspend fun fetchApprovalsInternal(showLoadingIfEmpty: Boolean) {
        if (showLoadingIfEmpty && _uiState.value.approvals.isEmpty()) {
            _uiState.update { it.copy(isLoadingApprovals = true) }
        }
        when (val result = httpClient.fetchApprovals()) {
            is ApiResult.Success -> {
                updateApprovalsList(result.value)
                _uiState.update { it.copy(isLoadingApprovals = false, errorMessage = null) }
            }
            is ApiResult.Failure -> {
                _uiState.update { it.copy(isLoadingApprovals = false) }
                if (result.error is ApiError.Unauthorized) {
                    handleSessionExpired()
                } else {
                    _uiState.update { it.copy(errorMessage = formatGeneralError(result.error)) }
                }
            }
        }
    }

    private fun updateApprovalsList(items: List<ApprovalItem>) {
        _uiState.update { state ->
            val nextTab = if (!state.hasChosenInitialTab) {
                if (items.isNotEmpty()) MainTab.Approvals else MainTab.Chats
            } else {
                state.selectedTab
            }
            val ids = items.mapTo(HashSet()) { it.id }
            val open = state.openApprovalId
            // Answered in its terminal or on another device: its screen closes now.
            val goneWhileOpen = open != null && open !in ids
            val asked = pendingOpenApprovalId?.takeIf { id ->
                items.any { it.id == id && ApprovalLogic.needsReview(it) }
            }
            state.copy(
                approvals = items,
                isLoadingApprovals = false,
                selectedTab = nextTab,
                hasChosenInitialTab = true,
                openApprovalId = asked ?: open.takeUnless { goneWhileOpen },
                approvalChoices = state.approvalChoices.filterKeys { it in ids },
                toastMessage = if (goneWhileOpen && open !in state.decidingIds) {
                    app.getString(R.string.approvals_gone_while_open)
                } else {
                    state.toastMessage
                },
            )
        }
        pendingOpenApprovalId = null
    }

    private fun decideApproval(
        item: ApprovalItem,
        approved: Boolean,
        reason: String?,
        whole: Boolean = false,
        answers: Map<String, String> = emptyMap(),
    ) {
        if (item.id in _uiState.value.decidingIds) return
        viewModelScope.launch {
            _uiState.update { it.copy(decidingIds = it.decidingIds + item.id, errorMessage = null) }
            when (val result = httpClient.decideApproval(item.id, approved, reason, whole, answers)) {
                is ApiResult.Success -> {
                    _uiState.update { state ->
                        state.copy(
                            approvals = state.approvals.filterNot { it.id == item.id },
                            openApprovalId = state.openApprovalId.takeUnless { it == item.id },
                            approvalChoices = state.approvalChoices - item.id,
                            decidingIds = state.decidingIds - item.id,
                        )
                    }
                    fetchApprovalsInternal(showLoadingIfEmpty = false)
                }
                is ApiResult.Failure -> {
                    _uiState.update { it.copy(decidingIds = it.decidingIds - item.id) }
                    when (result.error) {
                        is ApiError.Unauthorized -> handleSessionExpired()
                        is ApiError.Conflict -> {
                            // After the reload, which clears the message when it succeeds.
                            fetchApprovalsInternal(showLoadingIfEmpty = false)
                            _uiState.update {
                                it.copy(
                                    openApprovalId = it.openApprovalId.takeUnless { id -> id == item.id },
                                    errorMessage = app.getString(R.string.approvals_resolved_conflict),
                                )
                            }
                        }
                        else -> {
                            _uiState.update { it.copy(errorMessage = formatGeneralError(result.error)) }
                        }
                    }
                }
            }
        }
    }

    private fun handleSessionExpired() {
        proposalsLoadSeq.incrementAndGet()
        waitingLoadSeq.incrementAndGet()
        normsLoadSeq.incrementAndGet()
        frequent.reset()
        record.reset()
        files.reset()
        groupOpen.reset()
        pictures.reset()
        waker.reset()
        TerminalData.clear(app)
        management.reset()
        unansweredLoadSeq.incrementAndGet()
        stopLiveLoops()
        val inFlightDrafts = cancelAndResetChatSync(preserveInFlightDrafts = true)
        httpClient.clearLocalSession()
        val preservedDrafts = _uiState.value.drafts.toMutableMap()
        for ((key, unsentText) in inFlightDrafts) {
            val existing = preservedDrafts[key]
            preservedDrafts[key] = if (existing.isNullOrBlank()) {
                unsentText
            } else {
                "$unsentText\n$existing"
            }
        }
        _uiState.update {
            AppUiState(
                screen = AppScreen.Login,
                loginState = LoginUiState(
                    serverUrl = httpClient.lastServerUrl(),
                    sessionExpiredNotice = true,
                    canBiometricSignIn = biometricStore.hasEnrolledDevice(),
                ),
                drafts = preservedDrafts,
            )
        }
    }

    private fun formatAuthError(error: ApiError, isTotpStep: Boolean): String {
        return when (error) {
            is ApiError.Unauthorized -> app.getString(
                if (isTotpStep) R.string.error_invalid_totp else R.string.error_invalid_credentials,
            )
            is ApiError.RateLimited -> app.getString(R.string.error_rate_limited, error.retryAfterSeconds)
            is ApiError.BrokerUnavailable -> app.getString(R.string.error_broker_unavailable)
            is ApiError.Network -> app.getString(R.string.error_network)
            is ApiError.BadRequest -> error.message.ifBlank { app.getString(R.string.error_invalid_url) }
            is ApiError.CsrfInvalid -> app.getString(R.string.error_generic, error.message)
            is ApiError.NotFound -> app.getString(R.string.error_generic, error.message)
            is ApiError.Conflict -> app.getString(R.string.error_generic, error.message)
            is ApiError.PayloadTooLarge -> app.getString(R.string.error_generic, error.message)
            is ApiError.Http -> app.getString(R.string.error_generic, error.message)
        }
    }

    private fun formatGeneralError(error: ApiError): String {
        return when (error) {
            is ApiError.RateLimited -> app.getString(R.string.error_rate_limited, error.retryAfterSeconds)
            is ApiError.BrokerUnavailable -> app.getString(R.string.error_broker_unavailable)
            is ApiError.Network -> app.getString(R.string.error_network)
            is ApiError.Unauthorized -> app.getString(R.string.status_session_expired)
            is ApiError.CsrfInvalid -> app.getString(R.string.error_generic, error.message)
            is ApiError.NotFound -> app.getString(R.string.error_generic, error.message)
            is ApiError.Conflict -> app.getString(R.string.approvals_resolved_conflict)
            is ApiError.BadRequest -> app.getString(R.string.error_generic, error.message)
            is ApiError.PayloadTooLarge -> app.getString(R.string.chats_file_too_large)
            is ApiError.Http -> app.getString(R.string.error_generic, error.message)
        }
    }

    override fun onCleared() {
        notifications?.showing(null)
        stopLiveLoops()
        super.onCleared()
    }

    private sealed interface AttachmentReadResult {
        data object TooLarge : AttachmentReadResult
        data class Loaded(val attachment: PendingAttachment) : AttachmentReadResult
    }

    companion object {
        private const val APPROVAL_REFRESH_INTERVAL_MS = 15_000L
        private const val MAX_ATTACHMENT_BYTES = 25L * 1024L * 1024L

        private val BLOCKED_AUTO_OPEN_EXTENSIONS = setOf(
            "apk", "apks", "apkm", "xapk", "aab", "dex", "jar",
            "sh", "bat", "cmd", "exe", "msi", "dmg", "deb", "rpm",
        )
        private val BLOCKED_AUTO_OPEN_MIME_TYPES = setOf(
            "application/vnd.android.package-archive",
            "application/x-sh",
            "application/x-shellscript",
            "application/x-executable",
            "application/x-msdownload",
            "application/x-dosexec",
            "application/java-archive",
        )

        internal fun isBlockedAutoOpenAttachment(fileName: String, mimeType: String): Boolean {
            val ext = fileName.substringAfterLast('.', "").lowercase()
            if (ext in BLOCKED_AUTO_OPEN_EXTENSIONS) return true
            if (mimeType.lowercase() in BLOCKED_AUTO_OPEN_MIME_TYPES) return true
            return false
        }
    }
}
