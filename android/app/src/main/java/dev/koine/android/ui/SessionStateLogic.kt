package dev.koine.android.ui

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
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
    ): AppUiState {
        return AppUiState(
            screen = AppScreen.Login,
            loginState = LoginUiState(
                serverUrl = lastServerUrl,
                canBiometricSignIn = hasEnrolledBiometricDevice,
            ),
        )
    }
}
