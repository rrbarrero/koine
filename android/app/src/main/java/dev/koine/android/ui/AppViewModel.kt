package dev.koine.android.ui

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.koine.android.KoineApplication
import dev.koine.android.R
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.LoginStepResult
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.ui.components.ConnectionIndicator
import dev.koine.android.ui.login.LoginUiState
import dev.koine.android.ui.login.LoginUiStep
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

enum class AppScreen {
    Splash,
    Login,
    Main,
}

data class AppUiState(
    val screen: AppScreen = AppScreen.Splash,
    val loginState: LoginUiState = LoginUiState(),
    val session: ActiveSession? = null,
    val selectedTab: MainTab = MainTab.Approvals,
    val hasChosenInitialTab: Boolean = false,
    val connectionIndicator: ConnectionIndicator = ConnectionIndicator.Offline,
    val approvals: List<ApprovalItem> = emptyList(),
    val cards: Map<String, AgentCard> = emptyMap(),
    val hostLabels: Map<String, String> = emptyMap(),
    val isLoadingApprovals: Boolean = false,
    val decidingIds: Set<String> = emptySet(),
    val errorMessage: String? = null,
)

class AppViewModel(application: Application) : AndroidViewModel(application) {

    private val app = application as KoineApplication
    private val httpClient = app.httpClient
    private val sseClient = app.sseClient

    private val _uiState = MutableStateFlow(
        AppUiState(
            loginState = LoginUiState(serverUrl = httpClient.lastServerUrl()),
        ),
    )
    val uiState: StateFlow<AppUiState> = _uiState.asStateFlow()

    private var isInForeground = false
    private var sseJob: Job? = null
    private var approvalRefreshJob: Job? = null

    init {
        restoreSession()
    }

    private fun restoreSession() {
        viewModelScope.launch {
            when (val result = httpClient.restoreSession()) {
                is ApiResult.Success -> {
                    val session = result.value
                    if (session != null) {
                        enterAuthenticated(session)
                    } else {
                        _uiState.update {
                            it.copy(
                                screen = AppScreen.Login,
                                loginState = it.loginState.copy(serverUrl = httpClient.lastServerUrl()),
                            )
                        }
                    }
                }
                is ApiResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            screen = AppScreen.Login,
                            loginState = it.loginState.copy(
                                serverUrl = httpClient.lastServerUrl(),
                                sessionExpiredNotice = result.error is ApiError.Unauthorized,
                            ),
                        )
                    }
                }
            }
        }
    }

    fun onForegroundStart() {
        isInForeground = true
        if (_uiState.value.screen == AppScreen.Main) {
            startLiveLoops()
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
                is ApiResult.Success -> {
                    enterAuthenticated(result.value)
                }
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

    fun logout() {
        stopLiveLoops()
        viewModelScope.launch {
            httpClient.logout()
            _uiState.update {
                AppUiState(
                    screen = AppScreen.Login,
                    loginState = LoginUiState(serverUrl = httpClient.lastServerUrl()),
                )
            }
        }
    }

    private fun enterAuthenticated(session: ActiveSession) {
        _uiState.update {
            it.copy(
                screen = AppScreen.Main,
                session = session,
                loginState = LoginUiState(serverUrl = session.serverUrl),
                isLoadingApprovals = true,
                errorMessage = null,
            )
        }
        viewModelScope.launch {
            fetchApprovalsInternal(showLoadingIfEmpty = true)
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
                if (items.isNotEmpty()) MainTab.Approvals else state.selectedTab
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
                    // Only remove after HTTP 204 succeeds.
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
        _uiState.update {
            AppUiState(
                screen = AppScreen.Login,
                loginState = LoginUiState(
                    serverUrl = httpClient.lastServerUrl(),
                    sessionExpiredNotice = true,
                ),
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
            is ApiError.Conflict -> app.getString(R.string.approvals_resolved_conflict)
            is ApiError.BadRequest -> app.getString(R.string.error_generic, error.message)
            is ApiError.PayloadTooLarge -> app.getString(R.string.error_generic, error.message)
            is ApiError.Http -> app.getString(R.string.error_generic, error.message)
        }
    }

    override fun onCleared() {
        stopLiveLoops()
        super.onCleared()
    }

    companion object {
        private const val APPROVAL_REFRESH_INTERVAL_MS = 15_000L
    }
}
