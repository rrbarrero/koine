package dev.koine.android.ui.speech

import android.content.Context
import android.content.Intent
import android.content.ActivityNotFoundException
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.requiredHeight
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.koine.android.R
import dev.koine.android.ui.theme.KoineTheme
import dev.koine.android.data.model.ChatMessage
import kotlinx.coroutines.flow.MutableStateFlow

internal object ReadAloud {
    val current = MutableStateFlow<ChatMessage?>(null)
    val notice = MutableStateFlow<Int?>(null)
    val speed = MutableStateFlow(1f)
    private val warnedLanguages = mutableSetOf<String>()

    fun warnFallback(language: String) {
        if (warnedLanguages.add(language)) notice.value = R.string.speech_fallback
    }

    val SUPPORTED_RATES = listOf(1f, 1.25f, 1.5f)
    private fun preferences(context: Context) = context.getSharedPreferences("read_aloud", Context.MODE_PRIVATE)

    fun loadSpeed(context: Context): Float {
        val saved = preferences(context).getFloat("speed", 1f)
        val normalized = if (saved in SUPPORTED_RATES) saved else 1f
        speed.value = normalized
        return normalized
    }

    fun setSpeed(context: Context, rate: Float) {
        val normalized = if (rate in SUPPORTED_RATES) rate else 1f
        speed.value = normalized
        preferences(context).edit().putFloat("speed", normalized).apply()
    }

    fun play(context: Context, message: ChatMessage) {
        loadSpeed(context)
        notice.value = null
        current.value = message
        try {
            ContextCompat.startForegroundService(context, Intent(context, ReadAloudService::class.java))
        } catch (_: RuntimeException) {
            current.value = null
            notice.value = R.string.speech_unavailable
        }
    }

    fun cycleSpeed(context: Context) {
        val next = SUPPORTED_RATES[(SUPPORTED_RATES.indexOf(speed.value) + 1) % SUPPORTED_RATES.size]
        setSpeed(context, next)
    }

    fun stop() {
        current.value = null
        notice.value = null
    }
}

@Composable
internal fun ReadAloudButton(message: ChatMessage) {
    val context = LocalContext.current
    val current by ReadAloud.current.collectAsStateWithLifecycle()
    val playing = current?.id == message.id && current?.peer == message.peer && current?.group == message.group
    if (playing) {
        val speed by ReadAloud.speed.collectAsStateWithLifecycle()
        val label = when (speed) {
            1.25f -> "1.25×"
            1.5f -> "1.5×"
            else -> "1×"
        }
        val description = stringResource(R.string.speech_speed)
        TextButton(
            onClick = { ReadAloud.cycleSpeed(context) },
            modifier = Modifier.requiredHeight(48.dp).semantics { contentDescription = "$description $label" },
            contentPadding = PaddingValues(horizontal = 8.dp),
        ) { Text(label) }
    }
    IconButton(
        modifier = Modifier.requiredSize(48.dp),
        onClick = { if (playing) ReadAloud.stop() else ReadAloud.play(context, message) },
    ) {
        Icon(
            if (playing) Icons.Filled.Stop else Icons.Filled.PlayArrow,
            stringResource(if (playing) R.string.speech_stop else R.string.speech_play),
            modifier = Modifier.size(20.dp),
            tint = KoineTheme.colors.mutedForeground,
        )
    }
}

@Composable
internal fun SpeechNotice() {
    val context = LocalContext.current
    val notice by ReadAloud.notice.collectAsStateWithLifecycle()
    val resource = notice ?: return
    AlertDialog(
        onDismissRequest = { ReadAloud.notice.value = null },
        text = { Text(stringResource(resource)) },
        confirmButton = {
            TextButton(onClick = {
                ReadAloud.notice.value = null
                try {
                    context.startActivity(Intent("com.android.settings.TTS_SETTINGS"))
                } catch (_: ActivityNotFoundException) {
                    context.startActivity(Intent(android.provider.Settings.ACTION_SETTINGS))
                } catch (_: SecurityException) {
                    context.startActivity(Intent(android.provider.Settings.ACTION_SETTINGS))
                }
            }) { Text(stringResource(R.string.speech_settings)) }
        },
        dismissButton = {
            TextButton(onClick = { ReadAloud.notice.value = null }) { Text(stringResource(R.string.speech_close)) }
        },
    )
}
