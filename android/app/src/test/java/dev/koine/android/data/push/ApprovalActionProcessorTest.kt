package dev.koine.android.data.push

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class ApprovalActionProcessorTest {

    private val session = ActiveSession(
        serverUrl = "https://bus.example.com",
        username = "admin",
        cookie = "cookie-1",
        csrf = "csrf-1",
        expiresAt = "2026-12-28T00:00:00Z",
    )

    @Test
    fun successCancelsNotification() = runBlocking {
        val events = mutableListOf<String>()
        val processor = ApprovalActionProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            decideApproval = { _, _ -> ApiResult.Success(Unit) },
            onCancelNotification = { events += "cancel:$it" },
            onShowAlreadyResolved = { events += "resolved:$it" },
            onShowTimedOut = { events += "timeout:$it" },
            onShowFailed = { events += "failed:$it" },
        )

        val outcome = processor.execute("ap-1", approved = true)
        assertEquals(ApprovalActionOutcome.Decided, outcome)
        assertEquals(listOf("cancel:ap-1"), events)
    }

    @Test
    fun conflictShowsAlreadyResolvedFeedback() = runBlocking {
        val events = mutableListOf<String>()
        val processor = ApprovalActionProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            decideApproval = { _, _ -> ApiResult.Failure(ApiError.Conflict("already resolved")) },
            onCancelNotification = { events += "cancel:$it" },
            onShowAlreadyResolved = { events += "resolved:$it" },
            onShowTimedOut = { events += "timeout:$it" },
            onShowFailed = { events += "failed:$it" },
        )

        val outcome = processor.execute("ap-2", approved = false)
        assertEquals(ApprovalActionOutcome.AlreadyResolved, outcome)
        assertEquals(listOf("resolved:ap-2"), events)
    }

    @Test
    fun missingSessionShowsFailureFeedback() = runBlocking {
        val events = mutableListOf<String>()
        val processor = ApprovalActionProcessor(
            getCurrentSession = { null },
            restoreSession = { ApiResult.Success(null) },
            decideApproval = { _, _ -> ApiResult.Success(Unit) },
            onCancelNotification = { events += "cancel:$it" },
            onShowAlreadyResolved = { events += "resolved:$it" },
            onShowTimedOut = { events += "timeout:$it" },
            onShowFailed = { events += "failed:$it" },
        )

        val outcome = processor.execute("ap-3", approved = true)
        assertEquals(ApprovalActionOutcome.Failed, outcome)
        assertEquals(listOf("failed:ap-3"), events)
    }

    @Test
    fun networkErrorShowsFailureFeedback() = runBlocking {
        val events = mutableListOf<String>()
        val processor = ApprovalActionProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            decideApproval = { _, _ -> ApiResult.Failure(ApiError.Network("no route")) },
            onCancelNotification = { events += "cancel:$it" },
            onShowAlreadyResolved = { events += "resolved:$it" },
            onShowTimedOut = { events += "timeout:$it" },
            onShowFailed = { events += "failed:$it" },
        )

        val outcome = processor.execute("ap-4", approved = true)
        assertEquals(ApprovalActionOutcome.Failed, outcome)
        assertEquals(listOf("failed:ap-4"), events)
    }

    @Test
    fun timeoutShowsTimedOutFeedback() = runBlocking {
        val events = mutableListOf<String>()
        val processor = ApprovalActionProcessor(
            getCurrentSession = { session },
            restoreSession = { ApiResult.Success(session) },
            decideApproval = { _, _ ->
                delay(500)
                ApiResult.Success(Unit)
            },
            onCancelNotification = { events += "cancel:$it" },
            onShowAlreadyResolved = { events += "resolved:$it" },
            onShowTimedOut = { events += "timeout:$it" },
            onShowFailed = { events += "failed:$it" },
            timeoutMs = 50L,
        )

        val outcome = processor.execute("ap-5", approved = false)
        assertEquals(ApprovalActionOutcome.TimedOut, outcome)
        assertEquals(listOf("timeout:ap-5"), events)
    }
}
