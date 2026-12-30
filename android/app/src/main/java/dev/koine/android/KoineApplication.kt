package dev.koine.android

import android.app.Application
import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.push.MessageNotifications
import dev.koine.android.data.storage.AppSettingsStore
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SecureSessionStore

class KoineApplication : Application() {
    internal val messageNotifications by lazy { MessageNotifications(this) }
    @Volatile
    internal var cachedCards: Map<String, AgentCard> = emptyMap()
    val appSettingsStore: AppSettingsStore by lazy { AppSettingsStore(this) }
    val sessionStore: SecureSessionStore by lazy { SecureSessionStore(this) }
    val biometricDeviceStore: BiometricDeviceStore by lazy { BiometricDeviceStore(this) }
    val httpClient: KoineHttpClient by lazy { KoineHttpClient(sessionStore) }
    val sseClient: KoineSseClient by lazy { KoineSseClient(httpClient.sseClient) }

    override fun onCreate() {
        super.onCreate()
        KoineNotificationHelper.ensureChannels(this)
        messageNotifications.clearLegacy()
    }
}
