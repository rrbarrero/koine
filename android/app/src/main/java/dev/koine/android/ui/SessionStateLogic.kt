package dev.koine.android.ui

import dev.koine.android.ui.files.FilesState
import dev.koine.android.ui.groups.GroupOpenState
import dev.koine.android.ui.record.RecordState
import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.ui.login.LoginUiState

sealed interface RestoreOutcome {
    data class Authenticated(val session: ActiveSession) : RestoreOutcome
    data class ShowLogin(val loginState: LoginUiState) : RestoreOutcome
    data class ShowOfflineRetry(val error: ApiError) : RestoreOutcome
}

/**
 * Pure session-lifecycle transitions for startup restore and logout.
 */
object SessionStateLogic {

    fun evaluateRestoreResult(
        result: ApiResult<ActiveSession?>,
        lastServerUrl: String,
        hasEnrolledBiometricDevice: Boolean,
    ): RestoreOutcome {
        return when (result) {
            is ApiResult.Success -> {
                val session = result.value
                if (session != null) {
                    RestoreOutcome.Authenticated(session)
                } else {
                    RestoreOutcome.ShowLogin(
                        LoginUiState(
                            serverUrl = lastServerUrl,
                            canBiometricSignIn = hasEnrolledBiometricDevice,
                        ),
                    )
                }
            }
            is ApiResult.Failure -> {
                if (result.error is ApiError.Unauthorized) {
                    RestoreOutcome.ShowLogin(
                        LoginUiState(
                            serverUrl = lastServerUrl,
                            sessionExpiredNotice = true,
                            canBiometricSignIn = hasEnrolledBiometricDevice,
                        ),
                    )
                } else {
                    // Network or transient server failure: preserve stored session and offer retry.
                    RestoreOutcome.ShowOfflineRetry(result.error)
                }
            }
        }
    }

    fun buildLoggedOutState(
        lastServerUrl: String,
        hasEnrolledBiometricDevice: Boolean,
        showOfflineAgents: Boolean = false,
        readAloudSpeed: Float = 1f,
    ): AppUiState {
        return AppUiState(
            screen = AppScreen.Login,
            loginState = LoginUiState(
                serverUrl = lastServerUrl,
                canBiometricSignIn = hasEnrolledBiometricDevice,
            ),
            showOfflineAgents = showOfflineAgents,
            readAloudSpeed = readAloudSpeed,
        )
    }

    /**
     * Opens a chat thread and dismisses any full-screen overlay (Devices, Quotas,
     * Create Group, Group Detail) that would cover it, while preserving createGroupDraft.
     */
    fun applyOpenChatNavigation(state: AppUiState, target: ChatTarget): AppUiState {
        return state.copy(
            selectedTab = MainTab.Chats,
            hasChosenInitialTab = true,
            showDevicesScreen = false,
            showQuotasScreen = false,
            record = RecordState(),
            files = FilesState(),
            groupOpen = GroupOpenState(),
            showSessionsScreen = false,
            showSettingsScreen = false,
            showStarredScreen = false,
            showCreateGroupScreen = false,
            showGroupDetailSheet = false,
            showAgentDetailSheet = false,
            openApprovalId = null,
            groupDetailErrorMessage = null,
            openChat = target,
            threadMessages = emptyList(),
            threadAttachmentsEnabled = false,
            threadIsHistoryView = false,
            threadMoreBefore = false,
            threadMoreAfter = false,
            isLoadingThreadContext = false,
            highlightedMessageKey = null,
            isLoadingThread = true,
            threadErrorMessage = null,
        )
    }

    /**
     * Navigates to a main tab from a notification tap, dismissing any overlay or open chat
     * that would cover the destination while preserving createGroupDraft.
     */
    fun applyNotificationTabNavigation(state: AppUiState, tab: MainTab): AppUiState {
        return state.copy(
            selectedTab = tab,
            hasChosenInitialTab = true,
            showDevicesScreen = false,
            showQuotasScreen = false,
            record = RecordState(),
            files = FilesState(),
            groupOpen = GroupOpenState(),
            showSessionsScreen = false,
            showSettingsScreen = false,
            showStarredScreen = false,
            showCreateGroupScreen = false,
            showGroupDetailSheet = false,
            showAgentDetailSheet = false,
            openApprovalId = if (tab == MainTab.Approvals) state.openApprovalId else null,
            groupDetailErrorMessage = null,
            openChat = null,
            threadMessages = emptyList(),
            threadIsHistoryView = false,
            threadMoreBefore = false,
            threadMoreAfter = false,
            isLoadingThreadContext = false,
            highlightedMessageKey = null,
            threadErrorMessage = null,
            isLoadingThread = false,
        )
    }
}
