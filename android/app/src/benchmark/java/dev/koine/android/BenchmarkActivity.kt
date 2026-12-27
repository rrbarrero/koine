package dev.koine.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.ui.chats.ChatThreadScreen
import dev.koine.android.ui.theme.KoineTheme
import java.time.Instant

/**
 * Isolated R8-minified release benchmark harness for a 200-message code thread.
 * Included ONLY in the `benchmark` buildType, never in `release` or `debug`.
 */
class BenchmarkActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        val baseTime = Instant.now().minusSeconds(200 * 60L)
        val messages = (1..200).map { idx ->
            val isSent = idx % 3 == 0
            val text = if (idx % 2 == 0) {
                "Mensaje #$idx con bloque de código:\n```kotlin\nfun handleEvent$idx(id: String): Boolean {\n    return id.startsWith(\"koine-\") && $idx > 0\n}\n```\nComprobado en `koined`."
            } else {
                "Mensaje #$idx: revisión de estado en el bus de desarrollo con `cargo test --locked`."
            }
            ChatMessage(
                id = "bench-$idx",
                peer = "default:cachyos-codex",
                direction = if (isSent) "sent" else "received",
                text = text,
                at = baseTime.plusSeconds(idx * 60L).toString(),
            )
        }
        val cards = mapOf(
            "default:cachyos-codex" to AgentCard(
                id = "cachyos-codex",
                namespace = "default",
                kind = "codex",
                host = "cachyos-x8664",
                alias = "bloom",
                online = true,
            ),
        )
        val target = ChatTarget.Agent("default:cachyos-codex")

        setContent {
            var draft by remember { mutableStateOf("") }
            KoineTheme(darkTheme = false) {
                ChatThreadScreen(
                    target = target,
                    title = "bloom",
                    subtitle = "Conectado · Workstation",
                    isOnline = true,
                    group = null,
                    cards = cards,
                    messages = messages,
                    failedMessages = emptyList(),
                    attachmentsEnabled = true,
                    draftText = draft,
                    pendingAttachments = emptyList(),
                    isLoading = false,
                    isSending = false,
                    errorMessage = null,
                    onBack = { finish() },
                    onRefresh = {},
                    onDraftChange = { draft = it },
                    onPickAttachment = {},
                    onRemoveAttachment = {},
                    onSend = {},
                    onRetryFailed = {},
                    onDiscardFailed = {},
                    onDownloadAttachment = {},
                )
            }
        }
    }
}
