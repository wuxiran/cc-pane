package com.ccpanes.core.platform

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import com.ccpanes.core.AesGcmCipher
import com.ccpanes.core.EncryptedSecretStore
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.SecretCipher
import com.ccpanes.core.SecretStore
import com.ccpanes.core.TokenVault
import java.security.KeyStore
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

/**
 * Android Keystore 里的 AES-256-GCM 密钥：不可导出、只在本机可用（卸载 / 换机即失效，
 * 对应 iOS Keychain 的 `AfterFirstUnlockThisDeviceOnly`——不要求用户验证，后台重连可读）。
 */
object AndroidKeystore {
    private const val PROVIDER = "AndroidKeyStore"
    const val DEFAULT_ALIAS = "com.ccpanes.android.secrets.v1"

    /** 取（没有就生成）别名为 [alias] 的密钥。 */
    @Synchronized
    fun aesKey(alias: String = DEFAULT_ALIAS): SecretKey {
        val keyStore = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (keyStore.getKey(alias, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
            init(spec)
            generateKey()
        }
    }

    fun cipher(alias: String = DEFAULT_ALIAS): SecretCipher = AesGcmCipher { aesKey(alias) }
}

/**
 * 真机用的机密存储：值经 Keystore 密钥加密后存进 DataStore。
 * `service` 区分用途（设备令牌 / 本机模型的 API key…），与 iOS 的 Keychain service 对应。
 */
fun keystoreSecretStore(
    context: Context,
    service: String = EncryptedSecretStore.DEFAULT_SERVICE,
    store: KeyValueStore = DataStoreKeyValueStore.open(context, DataStoreKeyValueStore.SECRETS_NAME),
): SecretStore = EncryptedSecretStore(store, AndroidKeystore.cipher(), service)

/** 设备令牌保管（对应 iOS 的 `TokenVault.live`）。 */
fun liveTokenVault(context: Context): TokenVault = TokenVault(keystoreSecretStore(context))
