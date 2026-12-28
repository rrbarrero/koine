package dev.koine.android.ui.speech

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.IBinder
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.view.textclassifier.TextLanguage
import android.view.textclassifier.TextClassificationManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.koine.android.MainActivity
import dev.koine.android.R
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.ui.chats.SafeMarkdownParser
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.Locale

class ReadAloudService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val audio by lazy { getSystemService(AudioManager::class.java) }
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()
    private var engine: TextToSpeech? = null
    private var ready = false
    private var preparation: Job? = null
    private var start: ReadingStart? = null
    private var paused = false
    private var focused = false
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(attributes)
        .setWillPauseWhenDucked(true)
        .setOnAudioFocusChangeListener { change ->
            when (change) {
                AudioManager.AUDIOFOCUS_GAIN -> {
                    paused = false
                    playback.resume()
                }
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                    paused = true
                    playback.pause()
                }
                AudioManager.AUDIOFOCUS_LOSS -> finish()
            }
        }.build()

    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = finish()
    }

    private val playback = Playback(object : SpeechEngine {
        override fun enqueue(phrase: Phrase, id: String) {
            val tts = engine ?: return
            val result = tts.speak(phrase.text, TextToSpeech.QUEUE_ADD, null, id)
            if (result == TextToSpeech.ERROR) {
                finish(R.string.speech_unavailable)
            } else if (phrase.pauseAfter) {
                tts.playSilentUtterance(300, TextToSpeech.QUEUE_ADD, "pause:$id")
            }
        }

        override fun stop() {
            engine?.stop()
        }
    }) { finish() }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ContextCompat.registerReceiver(
            this, noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        scope.launch {
            ReadAloud.current.collect { next ->
                // A stop before Android delivers onStartCommand must wait for startForeground.
                if (next == null && start != null) finish()
            }
        }
        scope.launch {
            ReadAloud.speed.collect { speed ->
                if (ready) {
                    engine?.setSpeechRate(speed)
                    if (!paused) {
                        playback.pause()
                        playback.resume()
                    }
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        showNotification()
        val next = ReadAloud.current.value
        start = ReadingStart(startId, next)
        if (intent?.action == STOP || next == null) {
            finish()
            return START_NOT_STICKY
        }
        preparation?.cancel()
        playback.stop()
        if (ready) {
            prepare(next)
        } else if (engine == null) {
            try {
                engine = TextToSpeech(applicationContext) { status ->
                    scope.launch(Dispatchers.Main) { initialized(status) }
                }
            } catch (_: RuntimeException) {
                finish(R.string.speech_unavailable)
            }
        }
        return START_NOT_STICKY
    }

    private fun initialized(status: Int) {
        val tts = engine ?: return
        if (status != TextToSpeech.SUCCESS) {
            finish(R.string.speech_unavailable)
            return
        }
        ready = true
        tts.setAudioAttributes(attributes)
        tts.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(id: String) = Unit
            override fun onDone(id: String) {
                scope.launch { playback.complete(id) }
            }
            @Deprecated("Required by Android")
            override fun onError(id: String) {
                scope.launch {
                    if (playback.isCurrent(id)) finish(R.string.speech_unavailable)
                }
            }
        })
        start?.message?.let(::prepare)
    }

    private fun prepare(next: ChatMessage) {
        val locale = resources.configuration.locales[0]
        val labels = SpeechLabels(
            getString(R.string.speech_code), getString(R.string.speech_link),
            getString(R.string.speech_identifier),
            if (next.attachments.isEmpty()) "" else resources.getQuantityString(
                R.plurals.speech_attachments, next.attachments.size, next.attachments.size,
            ),
        )
        preparation = scope.launch {
            val blocks = withContext(Dispatchers.Default) {
                speechBlocks(SafeMarkdownParser.parseBlocks(next.text), labels)
            }
            if (blocks.isEmpty()) {
                finish()
                return@launch
            }
            val language = withContext(Dispatchers.IO) { detectLanguage(next.text, locale) }
            val tts = engine ?: return@launch
            val voices = tts.voices.orEmpty().associateBy { it.name }
            val local = selectVoice(voices.values.map {
                LocalVoice(it.name, it.locale, it.isNetworkConnectionRequired,
                    TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED in it.features.orEmpty(), it.quality)
            }, language, locale, tts.defaultVoice?.name)
            if (local == null || tts.setVoice(voices.getValue(local.name)) != TextToSpeech.SUCCESS) {
                finish(R.string.speech_unavailable)
                return@launch
            }
            if (local.locale.languageKey() != language.languageKey()) ReadAloud.warnFallback(language.languageKey())
            val phrases = withContext(Dispatchers.Default) {
                splitSpeech(blocks, local.locale, TextToSpeech.getMaxSpeechInputLength())
            }
            if (ReadAloud.current.value !== next) return@launch
            tts.setSpeechRate(ReadAloud.speed.value)
            if (!focused) {
                focused = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
                if (!focused) {
                    finish()
                    return@launch
                }
            }
            playback.start(phrases, paused)
        }
    }

    private fun detectLanguage(text: String, fallback: Locale): Locale {
        if (text.isBlank()) return fallback
        return try {
            val classifier = getSystemService(TextClassificationManager::class.java).textClassifier
            val detected = classifier.detectLanguage(TextLanguage.Request.Builder(text.take(4000)).build())
            if (detected.localeHypothesisCount > 0 && detected.getConfidenceScore(detected.getLocale(0)) >= 0.6f) {
                detected.getLocale(0).toLocale()
            } else fallback
        } catch (_: RuntimeException) {
            fallback
        }
    }

    private fun showNotification() {
        val channel = NotificationChannel(CHANNEL, getString(R.string.speech_channel), NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val stop = PendingIntent.getService(
            this, 0, Intent(this, ReadAloudService::class.java).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
            }, PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(this, CHANNEL)
            .setContentIntent(open)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(getString(R.string.speech_playing))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(android.R.drawable.ic_media_pause, getString(R.string.speech_stop), stop)
            .build()
        ServiceCompat.startForeground(this, ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
    }

    private fun finish(notice: Int? = null) {
        val finished = start ?: return
        start = null
        preparation?.cancel()
        playback.stop()
        if (finished.owns(ReadAloud.current.value)) {
            ReadAloud.current.value = null
            if (notice != null) ReadAloud.notice.value = notice
        }
        stopSelf(finished.id)
    }

    override fun onDestroy() {
        scope.cancel()
        unregisterReceiver(noisy)
        playback.stop()
        if (focused) audio.abandonAudioFocusRequest(focus)
        engine?.shutdown()
        if (start?.owns(ReadAloud.current.value) == true) ReadAloud.current.value = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    private companion object {
        const val CHANNEL = "koine_read_aloud"
        const val ID = 42005
        const val STOP = "dev.koine.android.STOP_READING"
    }
}
