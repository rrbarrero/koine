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
import dev.koine.android.data.chats.ChatLogic
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AdminAgentRecord
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.DeviceRecord
import dev.koine.android.data.model.FailedOutgoingMessage
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.model.MessageAttachment
import dev.koine.android.data.model.NamespaceRecord
import dev.koine.android.data.model.PendingAttachment
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.push.FcmTokenHelper
import dev.koine.android.data.storage.DecryptedDeviceCredential
import javax.crypto.Cipher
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
    val isLoadingThread: Boolean = false,
    val isSendingMessage: Boolean = false,
    val threadErrorMessage: String? = null,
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
    val showCreateGroupScreen: Boolean = false,
    val namespaces: List<NamespaceRecord> = emptyList(),
    val createGroupDraft: CreateGroupDraft = CreateGroupDraft(),
    val createGroupState: CreateGroupUiState = CreateGroupUiState(),
    val showGroupDetailSheet: Boolean = false,
    val groupDetailErrorMessage: String? = null,
    val mutatingGroupMemberIds: Set<String> = emptySet(),
    val isDeletingGroup: Boolean = false,
)

class AppViewModel(application: Application) : AndroidViewModel(application) {

    private val app = application as KoineApplication
    private val httpClient = app.httpClient
    private val sseClient = app.sseClient
    val biometricStore = app.biometricDeviceStore

    private val _uiState = MutableStateFlow(
        AppUiState(
            loginState = LoginUiState(
                serverUrl = httpClient.lastServerUrl(),
                canBiometricSignIn = biometricStore.hasEnrolledDevice(),
            ),
        ),
    )
    val uiState: StateFlow<AppUiState> = _uiState.asStateFlow()

    private var isInForeground = false
    private var sseJob: Job? = null
    private var approvalRefreshJob: Job? = null
    private var pendingDeepLinkChat: ChatTarget? = null
    private var pendingDeepLinkTab: MainTab? = null
    private val favoriteIntents = mutableMapOf<String, Boolean>()
    private val favoriteMutex = kotlinx.coroutines.sync.Mutex()

    init {
        restoreSession()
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
        httpClient.clearLocalSession()
        _uiState.update {
            SessionStateLogic.buildLoggedOutState(
                lastServerUrl = httpClient.lastServerUrl(),
                hasEnrolledBiometricDevice = biometricStore.hasEnrolledDevice(),
            )
        }
    }

    fun onForegroundStart() {
        isInForeground = true
        if (_uiState.value.screen == AppScreen.Main) {
            startLiveLoops()
            viewModelScope.launch {
                refreshGroupsOnly()
            }
        }
    }

    fun onForegroundStop() {
        isInForeground = false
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
        if (tab == MainTab.Agents) refreshAdminAgents()
    }

    fun refreshApprovals() {
        viewModelScope.launch {
            fetchApprovalsInternal(showLoadingIfEmpty = true)
        }
    }

    fun approve(item: ApprovalItem) {
        if (item.truncated) return
        decideApproval(item, approved = true, reason = null)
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
        viewModelScope.launch {
            fetchConversationsAndGroups(showLoadingIfEmpty = true)
        }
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

    // ---- Groups management ----

    fun toggleFavorite(target: ChatTarget) {
        val state = _uiState.value
        if (!state.favoritesSupported) return
        val key = target.key
        val nextOn = key !in state.favorites
        favoriteIntents[key] = nextOn
        _uiState.update { cur ->
            val updated = if (nextOn) cur.favorites + key else cur.favorites - key
            cur.copy(favorites = updated)
        }

        viewModelScope.launch {
            favoriteMutex.lock()
            try {
                val res = if (nextOn) {
                    httpClient.addFavorite(target.favoriteKind, target.favoriteId)
                } else {
                    httpClient.removeFavorite(target.favoriteKind, target.favoriteId)
                }
                when (res) {
                    is ApiResult.Success -> Unit
                    is ApiResult.Failure -> {
                        if (res.error is ApiError.Unauthorized) {
                            handleSessionExpired()
                            return@launch
                        }
                        if (favoriteIntents[key] == nextOn) {
                            _uiState.update { cur ->
                                val reverted = if (nextOn) cur.favorites - key else cur.favorites + key
                                val msg = when (res.error) {
                                    is ApiError.Conflict -> app.getString(R.string.chats_favorite_limit_error)
                                    else -> app.getString(R.string.chats_favorite_error, formatGeneralError(res.error))
                                }
                                cur.copy(favorites = reverted, toastMessage = msg)
                            }
                        }
                    }
                }
            } finally {
                if (favoriteIntents[key] == nextOn) {
                    favoriteIntents.remove(key)
                }
                favoriteMutex.unlock()
            }
        }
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
    }

    fun closeGroupDetail() {
        _uiState.update { it.copy(showGroupDetailSheet = false, groupDetailErrorMessage = null) }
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

    fun queueOpenChat(target: ChatTarget) {
        pendingDeepLinkTab = null
        if (_uiState.value.screen == AppScreen.Main) {
            openChat(target)
        } else {
            pendingDeepLinkChat = target
        }
    }

    fun queueSelectTabFromNotification(tab: MainTab) {
        pendingDeepLinkChat = null
        if (_uiState.value.screen == AppScreen.Main) {
            openTabFromNotification(tab)
        } else {
            pendingDeepLinkTab = tab
        }
    }

    fun openTabFromNotification(tab: MainTab) {
        _uiState.update { SessionStateLogic.applyNotificationTabNavigation(it, tab) }
        if (tab == MainTab.Approvals) refreshApprovals()
        if (tab == MainTab.Chats) refreshChatsList()
        if (tab == MainTab.Agents) refreshAdminAgents()
    }

    fun openChat(target: ChatTarget) {
        _uiState.update { SessionStateLogic.applyOpenChatNavigation(it, target) }
        viewModelScope.launch {
            loadOpenChatThread(target, markRead = true)
        }
    }

    fun closeChat() {
        _uiState.update {
            it.copy(
                openChat = null,
                threadMessages = emptyList(),
                threadErrorMessage = null,
                isLoadingThread = false,
            )
        }
    }

    fun refreshOpenChat() {
        val target = _uiState.value.openChat ?: return
        viewModelScope.launch {
            loadOpenChatThread(target, markRead = true)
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

        viewModelScope.launch {
            performSend(target = target, text = text, attachments = attachments)
        }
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
        viewModelScope.launch {
            performSend(target = failed.target, text = failed.text, attachments = failed.attachments)
        }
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
        stopLiveLoops()
        viewModelScope.launch {
            httpClient.logout()
            _uiState.update {
                SessionStateLogic.buildLoggedOutState(
                    lastServerUrl = httpClient.lastServerUrl(),
                    hasEnrolledBiometricDevice = biometricStore.hasEnrolledDevice(),
                )
            }
        }
    }

    private suspend fun performSend(
        target: ChatTarget,
        text: String,
        attachments: List<PendingAttachment>,
    ) {
        when (target) {
            is ChatTarget.Agent -> {
                when (val res = httpClient.sendAgentMessage(target.identity, text, attachments)) {
                    is ApiResult.Success -> {
                        val sentMsg = res.value
                        _uiState.update { state ->
                            val updated = if (state.openChat == target) {
                                ChatLogic.mergeMessage(state.threadMessages, sentMsg, isGroup = false)
                            } else {
                                state.threadMessages
                            }
                            val updatedSummaries = upsertAgentSummary(
                                current = state.agentSummaries,
                                peer = target.identity,
                                at = sentMsg.at.ifBlank { Instant.now().toString() },
                                text = sentMsg.text,
                                direction = "sent",
                                from = "operator",
                                filesCount = sentMsg.attachments.size,
                                incrementUnread = false,
                            )
                            state.copy(
                                threadMessages = updated,
                                agentSummaries = updatedSummaries,
                                isSendingMessage = false,
                            )
                        }
                    }
                    is ApiResult.Failure -> handleSendFailure(target, text, attachments, res.error)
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
                        val firstSent = res.value.sent.firstOrNull()
                        val mergedSent = firstSent?.copy(
                            id = res.value.messageId,
                            peers = res.value.sent.map { it.peer.substringAfter(':', it.peer) }.distinct(),
                        )
                        _uiState.update { state ->
                            val updated = if (state.openChat == target && mergedSent != null) {
                                ChatLogic.mergeMessage(state.threadMessages, mergedSent, isGroup = true)
                            } else {
                                state.threadMessages
                            }
                            val updatedGroupSummaries = upsertGroupSummary(
                                current = state.groupSummaries,
                                namespace = target.namespace,
                                name = target.name,
                                at = mergedSent?.at?.ifBlank { Instant.now().toString() } ?: Instant.now().toString(),
                                text = text,
                                direction = "sent",
                                from = "operator",
                                filesCount = attachments.size,
                                incrementUnread = false,
                            )
                            state.copy(
                                threadMessages = updated,
                                groupSummaries = updatedGroupSummaries,
                                isSendingMessage = false,
                            )
                        }
                    }
                    is ApiResult.Failure -> handleSendFailure(target, text, attachments, res.error)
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
            // Preserve unsent text as draft before redirecting to login!
            _uiState.update { state ->
                state.copy(
                    drafts = state.drafts + (target.key to text),
                    isSendingMessage = false,
                )
            }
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
            pendingDeepLinkChat?.let { target ->
                pendingDeepLinkChat = null
                openChat(target)
            } ?: pendingDeepLinkTab?.let { tab ->
                pendingDeepLinkTab = null
                openTabFromNotification(tab)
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

    private fun handleSseEvent(event: SseEvent) {
        when (event) {
            SseEvent.Connected -> {
                _uiState.update { it.copy(connectionIndicator = ConnectionIndicator.Live) }
                // Contract section 3: on every reconnect reload GET /conversations and the open chat.
                viewModelScope.launch {
                    fetchConversationsAndGroups(showLoadingIfEmpty = false)
                    _uiState.value.openChat?.let { loadOpenChatThread(it, markRead = false) }
                }
            }
            is SseEvent.Disconnected -> {
                _uiState.update { it.copy(connectionIndicator = ConnectionIndicator.Reconnecting) }
            }
            is SseEvent.Snapshot -> {
                val map = event.cards.associateBy { it.identity }
                _uiState.update { it.copy(cards = map) }
            }
            is SseEvent.CardUpdated -> {
                _uiState.update { state ->
                    state.copy(cards = state.cards + (event.card.identity to event.card))
                }
            }
            is SseEvent.CardRemoved -> {
                _uiState.update { state ->
                    state.copy(cards = state.cards - event.id)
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
                val merged = mergeFavoritesWithIntents(event.items.map { it.key }.toSet())
                _uiState.update { it.copy(favorites = merged, favoritesSupported = true) }
            }
            is SseEvent.Message -> {
                handleIncomingSseMessage(event.message)
            }
        }
    }

    private fun handleIncomingSseMessage(msg: ChatMessage) {
        val state = _uiState.value
        val isGroupMsg = !msg.group.isNullOrBlank()
        val open = state.openChat
        val direction = if (msg.isSent) "sent" else "received"
        val senderId = if (msg.isSent) {
            "operator"
        } else {
            msg.from.substringAfter(':', msg.from)
        }

        if (isGroupMsg) {
            val matchingGroup = state.groups.find { ChatLogic.belongsToGroupChat(msg, it) }
            val isOpen = open is ChatTarget.Group && matchingGroup != null && open.groupId == matchingGroup.id
            val groupName = matchingGroup?.name ?: msg.group.orEmpty().substringAfter(':', msg.group.orEmpty())
            val groupNs = matchingGroup?.namespace ?: msg.group.orEmpty().substringBefore(':', "default")
            val incrementUnread = !isOpen && ChatLogic.countsAsUnread(msg)

            _uiState.update { cur ->
                val updatedThread = if (isOpen) {
                    ChatLogic.mergeMessage(cur.threadMessages, msg, isGroup = true)
                } else {
                    cur.threadMessages
                }
                val updatedSummaries = upsertGroupSummary(
                    current = cur.groupSummaries,
                    namespace = groupNs,
                    name = groupName,
                    at = msg.at,
                    text = msg.text,
                    direction = direction,
                    from = senderId,
                    filesCount = msg.attachments.size,
                    incrementUnread = incrementUnread,
                )
                cur.copy(threadMessages = updatedThread, groupSummaries = updatedSummaries)
            }
            if (isOpen && ChatLogic.countsAsUnread(msg)) {
                viewModelScope.launch { httpClient.markGroupConversationRead((open as ChatTarget.Group).groupId) }
            }
        } else {
            val isOpen = open is ChatTarget.Agent && ChatLogic.belongsToAgentChat(msg, open.identity)
            val incrementUnread = !isOpen && ChatLogic.countsAsUnread(msg)

            _uiState.update { cur ->
                val updatedThread = if (isOpen) {
                    ChatLogic.mergeMessage(cur.threadMessages, msg, isGroup = false)
                } else {
                    cur.threadMessages
                }
                val updatedSummaries = upsertAgentSummary(
                    current = cur.agentSummaries,
                    peer = msg.peer,
                    at = msg.at,
                    text = msg.text,
                    direction = direction,
                    from = senderId,
                    filesCount = msg.attachments.size,
                    incrementUnread = incrementUnread,
                )
                cur.copy(threadMessages = updatedThread, agentSummaries = updatedSummaries)
            }
            if (isOpen && ChatLogic.countsAsUnread(msg)) {
                viewModelScope.launch { httpClient.markAgentConversationRead((open as ChatTarget.Agent).identity) }
            }
        }
    }

    private fun upsertAgentSummary(
        current: List<AgentConversationSummary>,
        peer: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): List<AgentConversationSummary> {
        val list = current.toMutableList()
        val idx = list.indexOfFirst { it.peer == peer }
        if (idx >= 0) {
            val existing = list[idx]
            list[idx] = existing.copy(
                lastAt = at.ifBlank { existing.lastAt },
                unread = if (incrementUnread) existing.unread + 1 else existing.unread,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        } else {
            list += AgentConversationSummary(
                peer = peer,
                lastAt = at,
                unread = if (incrementUnread) 1 else 0,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        }
        return list
    }

    private fun upsertGroupSummary(
        current: List<GroupConversationSummary>,
        namespace: String,
        name: String,
        at: String,
        text: String,
        direction: String,
        from: String,
        filesCount: Int,
        incrementUnread: Boolean,
    ): List<GroupConversationSummary> {
        val list = current.toMutableList()
        val groupId = "$namespace:$name"
        val idx = list.indexOfFirst { it.groupId == groupId || it.name == name }
        if (idx >= 0) {
            val existing = list[idx]
            list[idx] = existing.copy(
                lastAt = at.ifBlank { existing.lastAt },
                unread = if (incrementUnread) existing.unread + 1 else existing.unread,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        } else {
            list += GroupConversationSummary(
                namespace = namespace,
                name = name,
                lastAt = at,
                unread = if (incrementUnread) 1 else 0,
                lastText = text,
                lastDirection = direction,
                lastFrom = from,
                lastFiles = filesCount,
            )
        }
        return list
    }

    private fun mergeFavoritesWithIntents(serverKeys: Set<String>): Set<String> {
        val result = serverKeys.toMutableSet()
        for ((k, on) in favoriteIntents) {
            if (on) result.add(k) else result.remove(k)
        }
        return result
    }

    private suspend fun fetchConversationsAndGroups(showLoadingIfEmpty: Boolean) {
        if (showLoadingIfEmpty && _uiState.value.agentSummaries.isEmpty() && _uiState.value.groups.isEmpty()) {
            _uiState.update { it.copy(isLoadingChats = true) }
        }
        when (val conv = httpClient.fetchConversationsActivity()) {
            is ApiResult.Success -> {
                val serverFavs = conv.value.favorites
                _uiState.update {
                    it.copy(
                        agentSummaries = conv.value.agents,
                        groupSummaries = conv.value.groups,
                        favoritesSupported = serverFavs != null,
                        favorites = if (serverFavs != null) {
                            mergeFavoritesWithIntents(serverFavs.map { f -> f.key }.toSet())
                        } else {
                            emptySet()
                        },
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
                if (_uiState.value.openChat == target) {
                    val isGroup = target is ChatTarget.Group
                    val deduped = result.value.messages.fold(emptyList<ChatMessage>()) { acc, m ->
                        ChatLogic.mergeMessage(acc, m, isGroup = isGroup)
                    }
                    _uiState.update {
                        it.copy(
                            threadMessages = deduped,
                            threadAttachmentsEnabled = result.value.attachments,
                            isLoadingThread = false,
                            threadErrorMessage = null,
                        )
                    }
                    if (markRead) {
                        when (target) {
                            is ChatTarget.Agent -> {
                                httpClient.markAgentConversationRead(target.identity)
                                _uiState.update { st ->
                                    st.copy(
                                        agentSummaries = st.agentSummaries.map {
                                            if (it.peer == target.identity) it.copy(unread = 0) else it
                                        },
                                    )
                                }
                            }
                            is ChatTarget.Group -> {
                                httpClient.markGroupConversationRead(target.groupId)
                                _uiState.update { st ->
                                    st.copy(
                                        groupSummaries = st.groupSummaries.map {
                                            if (it.groupId == target.groupId || it.name == target.name) {
                                                it.copy(unread = 0)
                                            } else {
                                                it
                                            }
                                        },
                                    )
                                }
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
            state.copy(
                approvals = items,
                isLoadingApprovals = false,
                selectedTab = nextTab,
                hasChosenInitialTab = true,
            )
        }
    }

    private fun decideApproval(item: ApprovalItem, approved: Boolean, reason: String?) {
        if (item.id in _uiState.value.decidingIds) return
        viewModelScope.launch {
            _uiState.update { it.copy(decidingIds = it.decidingIds + item.id, errorMessage = null) }
            when (val result = httpClient.decideApproval(item.id, approved, reason)) {
                is ApiResult.Success -> {
                    _uiState.update { state ->
                        state.copy(
                            approvals = state.approvals.filterNot { it.id == item.id },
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
                            _uiState.update {
                                it.copy(errorMessage = app.getString(R.string.approvals_resolved_conflict))
                            }
                            fetchApprovalsInternal(showLoadingIfEmpty = false)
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
        stopLiveLoops()
        httpClient.clearLocalSession()
        val preservedDrafts = _uiState.value.drafts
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
