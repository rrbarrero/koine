package dev.koine.android.data.push

sealed interface KoinePushEvent {
    data class Approval(val id: String) : KoinePushEvent
    data class ApprovalResolved(val id: String) : KoinePushEvent
    data class Message(val id: String) : KoinePushEvent
    data class Proposal(val id: String) : KoinePushEvent
    data class Waiting(val id: String) : KoinePushEvent
    data class WaitingResolved(val id: String) : KoinePushEvent
    data class Unanswered(val id: String) : KoinePushEvent
}

/**
 * Parses FCM data-only payloads per API contract:
 * `{"v":"1","type":"approval"|"approval_resolved"|"message"|"proposal"|"waiting"|"waiting_resolved"|"unanswered","id":"..."}`
 * Unknown versions and unknown types are safely ignored.
 */
object FcmPayloadParser {
    fun parse(data: Map<String, String>): KoinePushEvent? {
        if (data["v"] != "1") return null
        val id = data["id"]?.takeIf { it.isNotBlank() } ?: return null
        return when (data["type"]) {
            "approval" -> KoinePushEvent.Approval(id)
            "approval_resolved" -> KoinePushEvent.ApprovalResolved(id)
            "message" -> KoinePushEvent.Message(id)
            "proposal" -> KoinePushEvent.Proposal(id)
            "waiting" -> KoinePushEvent.Waiting(id)
            "waiting_resolved" -> KoinePushEvent.WaitingResolved(id)
            "unanswered" -> KoinePushEvent.Unanswered(id)
            else -> null
        }
    }
}
