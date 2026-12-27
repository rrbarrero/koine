package dev.koine.android

import android.app.Application
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.push.KoineNotificationHelper
import dev.koine.android.data.storage.BiometricDeviceStore
import dev.koine.android.data.storage.SecureSessionStore

class KoineApplication : Application() {
    val sessionStore: SecureSessionStore by lazy { SecureSessionStore(this) }
    val biometricDeviceStore: BiometricDeviceStore by lazy { BiometricDeviceStore(this) }
    val httpClient: KoineHttpClient by lazy { KoineHttpClient(sessionStore) }
    val sseClient: KoineSseClient by lazy { KoineSseClient(httpClient.sseClient) }

    override fun onCreate() {
        super.onCreate()
        KoineNotificationHelper.ensureChannels(this)
    }
}
