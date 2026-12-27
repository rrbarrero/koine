package dev.koine.android.data.auth

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.LoginStepResult

/**
 * Abstraction for acquiring and refreshing a koined session.
 * Phase 1 uses username/password + TOTP; Phase 2 can plug in device credentials
 * without changing the rest of the application.
 */
interface SessionProvider {
    fun currentSession(): ActiveSession?
    fun lastServerUrl(): String
    suspend fun restoreSession(): ApiResult<ActiveSession?>
    suspend fun login(serverUrl: String, username: String, password: String): ApiResult<LoginStepResult>
    suspend fun verifyTotp(serverUrl: String, ticket: String, code: String): ApiResult<ActiveSession>
    suspend fun loginWithDevice(serverUrl: String, deviceId: String, secret: String): ApiResult<ActiveSession>
    suspend fun refreshSession(): ApiResult<ActiveSession>
    suspend fun logout(): ApiResult<Unit>
    fun clearLocalSession()
}
