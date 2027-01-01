package dev.koine.android.data.network

import dev.koine.android.data.model.ActiveSession
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.FavoriteItem
import dev.koine.android.data.model.HostLabel
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.RemovedCard
import dev.koine.android.data.model.StarChangeEvent
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.sse.EventSource
import okhttp3.sse.EventSourceListener
import okhttp3.sse.EventSources

sealed interface SseEvent {
    data object Connected : SseEvent
    data class Snapshot(val cards: List<AgentCard>) : SseEvent
    data class CardUpdated(val card: AgentCard) : SseEvent
    data class CardRemoved(val id: String) : SseEvent
    data class Approvals(val items: List<ApprovalItem>) : SseEvent
    data class HostLabels(val labels: List<HostLabel>) : SseEvent
    data class Favorites(val items: List<FavoriteItem>) : SseEvent
    data class StarredChanged(val change: StarChangeEvent) : SseEvent
    data object ProposalsChanged : SseEvent
    data object WaitingChanged : SseEvent
    data object QuestionsChanged : SseEvent
    data object NormsChanged : SseEvent
    data object ConfirmationsChanged : SseEvent
    data class Message(val message: ChatMessage) : SseEvent
    data class Disconnected(val statusCode: Int?, val reason: String?) : SseEvent
}

object SseEventParser {
    fun parse(type: String?, data: String): SseEvent? {
        return when (type) {
            "snapshot" -> runCatching {
                SseEvent.Snapshot(KoineJson.decodeFromString<List<AgentCard>>(data))
            }.getOrNull()
            "card" -> runCatching {
                SseEvent.CardUpdated(KoineJson.decodeFromString<AgentCard>(data))
            }.getOrNull()
            "removed" -> runCatching {
                SseEvent.CardRemoved(KoineJson.decodeFromString<RemovedCard>(data).id)
            }.getOrNull()
            "approvals" -> runCatching {
                SseEvent.Approvals(KoineJson.decodeFromString<List<ApprovalItem>>(data))
            }.getOrNull()
            "host_labels" -> runCatching {
                SseEvent.HostLabels(KoineJson.decodeFromString<List<HostLabel>>(data))
            }.getOrNull()
            "favorites" -> runCatching {
                SseEvent.Favorites(KoineJson.decodeFromString<List<FavoriteItem>>(data))
            }.getOrNull()
            "starred" -> runCatching {
                SseEvent.StarredChanged(KoineJson.decodeFromString<StarChangeEvent>(data))
            }.getOrNull()
            "proposals" -> SseEvent.ProposalsChanged
            "waiting" -> SseEvent.WaitingChanged
            "questions" -> SseEvent.QuestionsChanged
            "norms" -> SseEvent.NormsChanged
            "confirmations" -> SseEvent.ConfirmationsChanged
            "message" -> runCatching {
                SseEvent.Message(KoineJson.decodeFromString<ChatMessage>(data))
            }.getOrNull()
            // Explicitly ignore tasks and unknown events.
            else -> null
        }
    }
}

class KoineSseClient(
    private val sseHttpClient: OkHttpClient,
) {
    /**
     * Streams live events from GET /api/v1/admin/events with exponential backoff reconnect.
     * Callers must only collect this Flow while the app is in the foreground.
     */
    fun streamEvents(
        sessionProvider: () -> ActiveSession?,
        onUnauthorizedOrClosed: suspend () -> Boolean,
    ): Flow<SseEvent> = flow {
        var backoffMs = INITIAL_BACKOFF_MS
        while (true) {
            val session = sessionProvider() ?: break
            var receivedOpen = false
            var shouldStop = false

            singleConnection(session).collect { event ->
                when (event) {
                    is SseEvent.Connected -> {
                        receivedOpen = true
                        backoffMs = INITIAL_BACKOFF_MS
                        emit(event)
                    }
                    is SseEvent.Disconnected -> {
                        emit(event)
                        val sessionStillValid = onUnauthorizedOrClosed()
                        if (!sessionStillValid) {
                            shouldStop = true
                        }
                    }
                    else -> emit(event)
                }
            }

            if (shouldStop) break
            delay(backoffMs)
            backoffMs = if (receivedOpen) {
                INITIAL_BACKOFF_MS
            } else {
                (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
            }
        }
    }

    /**
     * Opens a short-lived SSE connection to read the initial `snapshot` of agent cards
     * and closes it immediately once received (or on error/timeout).
     */
    suspend fun fetchCardsSnapshot(
        session: ActiveSession,
        timeoutMs: Long = SNAPSHOT_TIMEOUT_MS,
    ): ApiResult<Map<String, AgentCard>> {
        val event = withTimeoutOrNull(timeoutMs) {
            singleConnection(session).firstOrNull {
                it is SseEvent.Snapshot || it is SseEvent.Disconnected
            }
        }
        return when (event) {
            is SseEvent.Snapshot -> ApiResult.Success(event.cards.associateBy { it.identity })
            is SseEvent.Disconnected -> {
                if (event.statusCode == 401) {
                    ApiResult.Failure(ApiError.Unauthorized(event.reason ?: "Unauthorized"))
                } else {
                    ApiResult.Failure(ApiError.Network(event.reason ?: "Disconnected"))
                }
            }
            else -> ApiResult.Failure(ApiError.Network("Timed out loading agent cards"))
        }
    }

    private fun singleConnection(session: ActiveSession): Flow<SseEvent> = callbackFlow {
        val request = Request.Builder()
            .url("${session.serverUrl}/api/v1/admin/events")
            .header("Cookie", "${KoineHttpClient.SESSION_COOKIE}=${session.cookie}")
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache")
            .get()
            .build()

        val factory = EventSources.createFactory(sseHttpClient)
        val listener = object : EventSourceListener() {
            override fun onOpen(eventSource: EventSource, response: Response) {
                trySend(SseEvent.Connected)
            }

            override fun onEvent(
                eventSource: EventSource,
                id: String?,
                type: String?,
                data: String,
            ) {
                SseEventParser.parse(type, data)?.let { trySend(it) }
            }

            override fun onClosed(eventSource: EventSource) {
                trySend(SseEvent.Disconnected(statusCode = null, reason = "closed"))
                close()
            }

            override fun onFailure(
                eventSource: EventSource,
                t: Throwable?,
                response: Response?,
            ) {
                trySend(SseEvent.Disconnected(statusCode = response?.code, reason = t?.message))
                close()
            }
        }

        val eventSource = factory.newEventSource(request, listener)
        awaitClose {
            eventSource.cancel()
        }
    }

    companion object {
        private const val INITIAL_BACKOFF_MS = 1_500L
        private const val MAX_BACKOFF_MS = 30_000L
        private const val SNAPSHOT_TIMEOUT_MS = 5_000L
    }
}
