package dev.koine.android.ui.approvals

import dev.koine.android.data.approvals.UnseenRequests
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.network.KoineApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.launch

/** Whether what agents ask reaches the operator, and the agents whose requests do not. */
class ManagementController(
    private val api: KoineApi,
    scope: CoroutineScope,
    private val state: () -> ManagementState,
    private val describe: (ApiError) -> String,
    private val onUnauthorized: () -> Unit,
    /** Turning it off withdraws what was open. */
    private val onChanged: () -> Unit,
    private val update: (ManagementState) -> Unit,
    private val updateUnseen: ((List<UnseenRequests>) -> List<UnseenRequests>) -> Unit,
    private val onError: (String) -> Unit,
) {
    private val jobs = SupervisorJob(scope.coroutineContext[Job])
    private val scope = CoroutineScope(scope.coroutineContext + jobs)
    private var reading: Job? = null

    fun reset() {
        jobs.cancelChildren()
        update(ManagementState())
        updateUnseen { emptyList() }
    }

    fun load(agent: String) {
        if (state().saving && state().agent == agent) return
        if (state().agent != agent) update(ManagementState(agent))
        reading?.cancel()
        reading = scope.launch {
            when (val res = api.fetchApprovalPolicy(agent)) {
                is ApiResult.Success -> update(ManagementState(agent, res.value))
                is ApiResult.Failure ->
                    if (res.error is ApiError.Unauthorized) onUnauthorized()
                    // What was last known may no longer be so.
                    else update(ManagementState(agent, error = describe(res.error)))
            }
        }
    }

    fun set(agent: String, managed: Boolean) {
        val before = state()
        if (before.agent != agent || before.policy == null || before.saving) return
        reading?.cancel()
        update(before.copy(saving = true, error = null))
        scope.launch {
            val error = (api.setApprovalManaged(agent, managed) as? ApiResult.Failure)?.error
            if (error is ApiError.Unauthorized) return@launch onUnauthorized()
            // Read again in both cases: after a lost answer, only koined knows how it was left.
            val now = api.fetchApprovalPolicy(agent)
            if (state().agent == agent) {
                val why = (error ?: (now as? ApiResult.Failure)?.error)?.let { if (it is ApiError.Conflict) it.message else describe(it) }
                update(ManagementState(agent, (now as? ApiResult.Success)?.value, error = why))
            }
            loadUnseen()
            onChanged()
        }
    }

    fun refreshUnseen() {
        scope.launch { loadUnseen() }
    }

    fun leaveUnseen(agent: String) {
        scope.launch {
            val error = (api.hideUnseen(agent) as? ApiResult.Failure)?.error
            when (error) {
                null -> updateUnseen { list -> list.filterNot { it.agent == agent } }
                is ApiError.Unauthorized -> onUnauthorized()
                else -> onError(describe(error))
            }
        }
    }

    private suspend fun loadUnseen() {
        when (val res = api.fetchUnseen()) {
            is ApiResult.Success -> updateUnseen { res.value.unseen }
            // An older koined has none; anything else keeps what there is.
            is ApiResult.Failure -> if (res.error is ApiError.NotFound) updateUnseen { emptyList() }
        }
    }
}
