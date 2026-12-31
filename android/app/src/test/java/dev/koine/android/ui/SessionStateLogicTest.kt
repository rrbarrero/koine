package dev.koine.android.ui

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.ui.chats.CreateGroupDraft
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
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

    @Test
    fun openChatFromNotificationClosesOverlaysAndPreservesCreateGroupDraft() {
        val draft = CreateGroupDraft(
            namespace = "default",
            name = "equipo-movil",
            description = "En curso",
            selectedMemberIds = setOf("mac-claude"),
        )
        val initial = AppUiState(
            screen = AppScreen.Main,
            selectedTab = MainTab.Agents,
            showDevicesScreen = true,
            showQuotasScreen = true,
            showCreateGroupScreen = true,
            showGroupDetailSheet = true,
            showAgentDetailSheet = true,
            groupDetailErrorMessage = "err",
            createGroupDraft = draft,
        )
        val target = ChatTarget.Agent("default:mac-claude")
        val updated = SessionStateLogic.applyOpenChatNavigation(initial, target)

        assertEquals(MainTab.Chats, updated.selectedTab)
        assertEquals(target, updated.openChat)
        assertFalse(updated.showDevicesScreen)
        assertFalse(updated.showQuotasScreen)
        assertFalse(updated.showCreateGroupScreen)
        assertFalse(updated.showGroupDetailSheet)
        assertFalse(updated.showAgentDetailSheet)
        assertNull(updated.groupDetailErrorMessage)
        assertEquals(draft, updated.createGroupDraft)
    }

    @Test
    fun notificationTabNavigationClosesOverlaysAndOpenChatWhilePreservingCreateGroupDraft() {
        val draft = CreateGroupDraft(
            namespace = "default",
            name = "borrador-grupo",
            description = "No perder al abrir aprobación",
            selectedMemberIds = setOf("bloom"),
        )
        val initial = AppUiState(
            screen = AppScreen.Main,
            selectedTab = MainTab.Chats,
            showDevicesScreen = true,
            showQuotasScreen = true,
            showCreateGroupScreen = true,
            showGroupDetailSheet = true,
            showAgentDetailSheet = true,
            openChat = ChatTarget.Agent("default:bloom"),
            createGroupDraft = draft,
        )
        val updated = SessionStateLogic.applyNotificationTabNavigation(initial, MainTab.Approvals)

        assertEquals(MainTab.Approvals, updated.selectedTab)
        assertNull(updated.openChat)
        assertFalse(updated.showDevicesScreen)
        assertFalse(updated.showQuotasScreen)
        assertFalse(updated.showCreateGroupScreen)
        assertFalse(updated.showGroupDetailSheet)
        assertFalse(updated.showAgentDetailSheet)
        assertEquals(draft, updated.createGroupDraft)
    }
}
