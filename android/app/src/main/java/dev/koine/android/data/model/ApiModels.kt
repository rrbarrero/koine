package dev.koine.android.data.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

val KoineJson: Json = Json {
    ignoreUnknownKeys = true
    isLenient = true
    explicitNulls = false
}

@Serializable
data class LoginRequest(
    val username: String,
    val password: String,
)

@Serializable
data class LoginResponse(
    val step: String,
    val ticket: String = "",
    val secret: String? = null,
    val uri: String? = null,
    val qr: String? = null,
)

@Serializable
data class TotpRequest(
    val ticket: String,
    val code: String,
)

@Serializable
data class SessionResponse(
    val username: String,
    val csrf: String,
    @SerialName("expires_at")
    val expiresAt: String,
    @SerialName("recovery_codes")
    val recoveryCodes: List<String>? = null,
    @SerialName("recovery_left")
    val recoveryLeft: Int? = null,
)

@Serializable
data class ErrorResponse(
    val error: String = "",
)

@Serializable
data class ApprovalItem(
    val id: String,
    val agent: String,
    val conversation: String = "",
    val tool: String = "",
    val summary: String = "",
    val truncated: Boolean = false,
    val cwd: String = "",
    @SerialName("expires_at")
    val expiresAt: String,
)

@Serializable
data class ApprovalDecisionRequest(
    val approved: Boolean,
    val reason: String? = null,
)

@Serializable
data class AgentCard(
    val id: String,
    val namespace: String = "default",
    val kind: String = "generic",
    val host: String = "",
    val cwd: String = "",
    val description: String = "",
    val online: Boolean = false,
    val since: String = "",
    val alias: String? = null,
    val version: String? = null,
    val approvals: List<String> = emptyList(),
) {
    val identity: String
        get() = "$namespace:$id"

    val displayName: String
        get() = alias?.takeIf { it.isNotBlank() } ?: id
}

@Serializable
data class RemovedCard(
    val id: String,
)

@Serializable
data class HostLabel(
    val host: String,
    val label: String,
    @SerialName("updated_at")
    val updatedAt: String? = null,
)

data class ActiveSession(
    val serverUrl: String,
    val username: String,
    val cookie: String,
    val csrf: String,
    val expiresAt: String,
)

sealed interface LoginStepResult {
    data class RequireCode(val ticket: String) : LoginStepResult
    data object RequireEnrollInWeb : LoginStepResult
}

sealed interface ApiError {
    data class Unauthorized(val message: String) : ApiError
    data class CsrfInvalid(val message: String) : ApiError
    data class Conflict(val message: String) : ApiError
    data class BadRequest(val message: String) : ApiError
    data class PayloadTooLarge(val message: String) : ApiError
    data class RateLimited(val retryAfterSeconds: Int, val message: String) : ApiError
    data class BrokerUnavailable(val message: String) : ApiError
    data class Network(val message: String) : ApiError
    data class Http(val code: Int, val message: String) : ApiError
}

sealed interface ApiResult<out T> {
    data class Success<T>(val value: T) : ApiResult<T>
    data class Failure(val error: ApiError) : ApiResult<Nothing>
}
