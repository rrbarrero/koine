package dev.koine.android

import android.app.Application
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.KoineSseClient
import dev.koine.android.data.storage.SecureSessionStore

class KoineApplication : Application() {
    val sessionStore: SecureSessionStore by lazy { SecureSessionStore(this) }
    val httpClient: KoineHttpClient by lazy { KoineHttpClient(sessionStore) }
    val sseClient: KoineSseClient by lazy { KoineSseClient(httpClient.sseClient) }
}
