package dev.koine.android.ui

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionStateLogicTest {

    @Test
    fun logoutPreservesBiometricSignInWhenDeviceEnrolled() {
        val state = SessionStateLogic.buildLoggedOutState(
            lastServerUrl = "https://bus.example.com",
            hasEnrolledBiometricDevice = true,
        )
        assertEquals(AppScreen.Login, state.screen)
        assertEquals("https://bus.example.com", state.loginState.serverUrl)
        assertTrue(state.loginState.canBiometricSignIn)
    }

    @Test
    fun logoutDisablesBiometricSignInWhenNoDeviceEnrolled() {
        val state = SessionStateLogic.buildLoggedOutState(
            lastServerUrl = "https://bus.example.com",
            hasEnrolledBiometricDevice = false,
        )
        assertEquals(AppScreen.Login, state.screen)
        assertFalse(state.loginState.canBiometricSignIn)
    }

    @Test
    fun restoreNetworkErrorShowsOfflineRetryInsteadOfLogin() {
        val outcome = SessionStateLogic.evaluateRestoreResult(
            result = ApiResult.Failure(ApiError.Network("Unable to resolve host")),
            lastServerUrl = "https://bus.example.com",
            hasEnrolledBiometricDevice = true,
        )
        assertTrue("Expected ShowOfflineRetry, got $outcome", outcome is RestoreOutcome.ShowOfflineRetry)
    }

    @Test
    fun restoreUnauthorizedShowsLoginWithExpiredNoticeAndBiometricOption() {
        val outcome = SessionStateLogic.evaluateRestoreResult(
            result = ApiResult.Failure(ApiError.Unauthorized("session expired")),
            lastServerUrl = "https://bus.example.com",
            hasEnrolledBiometricDevice = true,
        )
        assertTrue("Expected ShowLogin, got $outcome", outcome is RestoreOutcome.ShowLogin)
        val login = (outcome as RestoreOutcome.ShowLogin).loginState
        assertTrue(login.sessionExpiredNotice)
        assertTrue(login.canBiometricSignIn)
    }

    @Test
    fun restoreValidSessionAuthenticatesDirectly() {
        val session = ActiveSession(
            serverUrl = "https://bus.example.com",
            username = "admin",
            cookie = "c",
            csrf = "x",
            expiresAt = "2026-12-28T00:00:00Z",
        )
        val outcome = SessionStateLogic.evaluateRestoreResult(
            result = ApiResult.Success(session),
            lastServerUrl = "https://bus.example.com",
            hasEnrolledBiometricDevice = true,
        )
        assertEquals(RestoreOutcome.Authenticated(session), outcome)
    }
}
