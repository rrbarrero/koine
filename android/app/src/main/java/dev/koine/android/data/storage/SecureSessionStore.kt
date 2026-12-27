package dev.koine.android.data.storage

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class StoredSession(
    val serverUrl: String,
    val cookie: String,
    val username: String?,
)

interface SessionStorage {
    fun loadSession(): StoredSession?
    fun saveSession(serverUrl: String, cookie: String, username: String)
    fun clearSessionKeepServerUrl()
    fun loadLastServerUrl(): String
    fun saveLastServerUrl(serverUrl: String)
}

/**
 * Stores the session cookie encrypted with an Android Keystore AES-256-GCM key.
 * Passwords are never stored. SharedPreferences are excluded from cloud backup
 * and device transfer via backup_rules.xml and data_extraction_rules.xml.
 */
class SecureSessionStore(context: Context) : SessionStorage {

    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun loadSession(): StoredSession? {
        val serverUrl = prefs.getString(KEY_SERVER_URL, null)?.takeIf { it.isNotBlank() } ?: return null
        val encryptedCookie = prefs.getString(KEY_COOKIE_ENC, null) ?: return null
        val cookie = runCatching { decrypt(encryptedCookie) }.getOrNull()?.takeIf { it.isNotBlank() } ?: return null
        val username = prefs.getString(KEY_USERNAME, null)
        return StoredSession(
            serverUrl = serverUrl,
            cookie = cookie,
            username = username,
        )
    }

    override fun saveSession(serverUrl: String, cookie: String, username: String) {
        val encryptedCookie = encrypt(cookie)
        prefs.edit()
            .putString(KEY_SERVER_URL, serverUrl)
            .putString(KEY_COOKIE_ENC, encryptedCookie)
            .putString(KEY_USERNAME, username)
            .apply()
    }

    override fun clearSessionKeepServerUrl() {
        prefs.edit()
            .remove(KEY_COOKIE_ENC)
            .remove(KEY_USERNAME)
            .apply()
    }

    override fun loadLastServerUrl(): String {
        return prefs.getString(KEY_SERVER_URL, "") ?: ""
    }

    override fun saveLastServerUrl(serverUrl: String) {
        prefs.edit()
            .putString(KEY_SERVER_URL, serverUrl)
            .apply()
    }

    private fun getOrCreateKey(): SecretKey {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun encrypt(plaintext: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(plaintext.toByteArray(StandardCharsets.UTF_8))
        val combined = ByteArray(1 + iv.size + ciphertext.size)
        combined[0] = iv.size.toByte()
        System.arraycopy(iv, 0, combined, 1, iv.size)
        System.arraycopy(ciphertext, 0, combined, 1 + iv.size, ciphertext.size)
        return Base64.encodeToString(combined, Base64.NO_WRAP)
    }

    private fun decrypt(encoded: String): String {
        val combined = Base64.decode(encoded, Base64.NO_WRAP)
        require(combined.size > 13) { "Corrupted encrypted payload" }
        val ivLength = combined[0].toInt() and 0xFF
        val iv = combined.copyOfRange(1, 1 + ivLength)
        val ciphertext = combined.copyOfRange(1 + ivLength, combined.size)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(128, iv))
        val plainBytes = cipher.doFinal(ciphertext)
        return String(plainBytes, StandardCharsets.UTF_8)
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "koine_session_aes_gcm_v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val PREFS_NAME = "koine_secure_session"
        private const val KEY_SERVER_URL = "server_url"
        private const val KEY_COOKIE_ENC = "cookie_enc"
        private const val KEY_USERNAME = "username"
    }
}
