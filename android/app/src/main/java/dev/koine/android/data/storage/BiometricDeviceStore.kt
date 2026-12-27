package dev.koine.android.data.storage

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class EnrolledDeviceMetadata(
    val serverUrl: String,
    val deviceId: String,
    val deviceName: String,
)

data class DecryptedDeviceCredential(
    val serverUrl: String,
    val deviceId: String,
    val deviceName: String,
    val secret: String,
)

/**
 * Stores the device access secret encrypted with an Android Keystore AES-256-GCM key
 * that requires strong biometric authentication on every use and is invalidated if
 * new biometrics are enrolled on the device.
 */
class BiometricDeviceStore(context: Context) {

    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun hasEnrolledDevice(): Boolean = loadMetadata() != null && prefs.contains(KEY_SECRET_ENC)

    fun loadMetadata(): EnrolledDeviceMetadata? {
        val serverUrl = prefs.getString(KEY_SERVER_URL, null)?.takeIf { it.isNotBlank() } ?: return null
        val deviceId = prefs.getString(KEY_DEVICE_ID, null)?.takeIf { it.isNotBlank() } ?: return null
        val deviceName = prefs.getString(KEY_DEVICE_NAME, null)?.takeIf { it.isNotBlank() } ?: deviceId
        return EnrolledDeviceMetadata(serverUrl = serverUrl, deviceId = deviceId, deviceName = deviceName)
    }

    /**
     * Generates a fresh biometric-bound key and returns a Cipher initialized for ENCRYPT_MODE
     * to be passed into `BiometricPrompt.CryptoObject`.
     */
    fun createEncryptCipher(): Cipher {
        val key = generateFreshBiometricKey()
        return Cipher.getInstance(TRANSFORMATION).apply {
            init(Cipher.ENCRYPT_MODE, key)
        }
    }

    /**
     * Returns a Cipher initialized for DECRYPT_MODE to be passed into `BiometricPrompt.CryptoObject`.
     * Throws `KeyPermanentlyInvalidatedException` if device biometrics changed since enrollment.
     */
    @Throws(KeyPermanentlyInvalidatedException::class)
    fun createDecryptCipher(): Cipher {
        val encoded = prefs.getString(KEY_SECRET_ENC, null)
            ?: throw IllegalStateException("No enrolled device secret")
        val combined = Base64.decode(encoded, Base64.NO_WRAP)
        require(combined.size > 13) { "Corrupted device secret" }
        val ivLen = combined[0].toInt() and 0xFF
        val iv = combined.copyOfRange(1, 1 + ivLen)

        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val key = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
            ?: throw KeyPermanentlyInvalidatedException("Device biometric key missing")

        return Cipher.getInstance(TRANSFORMATION).apply {
            init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, iv))
        }
    }

    fun saveEncryptedSecret(
        serverUrl: String,
        deviceId: String,
        deviceName: String,
        secret: String,
        authenticatedCipher: Cipher,
    ) {
        val iv = authenticatedCipher.iv
        val ciphertext = authenticatedCipher.doFinal(secret.toByteArray(StandardCharsets.UTF_8))
        val combined = ByteArray(1 + iv.size + ciphertext.size)
        combined[0] = iv.size.toByte()
        System.arraycopy(iv, 0, combined, 1, iv.size)
        System.arraycopy(ciphertext, 0, combined, 1 + iv.size, ciphertext.size)
        val encoded = Base64.encodeToString(combined, Base64.NO_WRAP)

        prefs.edit()
            .putString(KEY_SERVER_URL, serverUrl)
            .putString(KEY_DEVICE_ID, deviceId)
            .putString(KEY_DEVICE_NAME, deviceName)
            .putString(KEY_SECRET_ENC, encoded)
            .apply()
    }

    fun decryptSecret(authenticatedCipher: Cipher): DecryptedDeviceCredential {
        val meta = loadMetadata() ?: throw IllegalStateException("No enrolled device metadata")
        val encoded = prefs.getString(KEY_SECRET_ENC, null)
            ?: throw IllegalStateException("No enrolled device secret")
        val combined = Base64.decode(encoded, Base64.NO_WRAP)
        val ivLen = combined[0].toInt() and 0xFF
        val ciphertext = combined.copyOfRange(1 + ivLen, combined.size)
        val plain = authenticatedCipher.doFinal(ciphertext)
        return DecryptedDeviceCredential(
            serverUrl = meta.serverUrl,
            deviceId = meta.deviceId,
            deviceName = meta.deviceName,
            secret = String(plain, StandardCharsets.UTF_8),
        )
    }

    fun clearDeviceCredential() {
        prefs.edit().clear().apply()
        runCatching {
            val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            if (keyStore.containsAlias(KEY_ALIAS)) {
                keyStore.deleteEntry(KEY_ALIAS)
            }
        }
    }

    private fun generateFreshBiometricKey(): SecretKey {
        runCatching {
            val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            if (keyStore.containsAlias(KEY_ALIAS)) {
                keyStore.deleteEntry(KEY_ALIAS)
            }
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val builder = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            @Suppress("DEPRECATION")
            builder.setUserAuthenticationValidityDurationSeconds(-1)
        }

        generator.init(builder.build())
        return generator.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "koine_device_secret_bio_v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val PREFS_NAME = "koine_biometric_device"
        private const val KEY_SERVER_URL = "server_url"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_SECRET_ENC = "secret_enc"
    }
}
