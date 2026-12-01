package com.ccpanes.core

import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import javax.crypto.Cipher
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** 机密存储抽象：真机走 Android Keystore 加密后落盘，单测注入内存实现。 */
interface SecretStore {
    @Throws(SecretStoreError::class)
    fun read(account: String): String?

    @Throws(SecretStoreError::class)
    fun write(value: String, account: String)

    @Throws(SecretStoreError::class)
    fun delete(account: String)
}

class SecretStoreError(val detail: String, cause: Throwable? = null) : Exception("密钥库操作失败（$detail）", cause)

/** 内存实现（单测 / 预览）。 */
class MemorySecretStore(initial: Map<String, String> = emptyMap()) : SecretStore {
    private val values = ConcurrentHashMap(initial)

    val all: Map<String, String> get() = values.toMap()

    override fun read(account: String): String? = values[account]

    override fun write(value: String, account: String) {
        values[account] = value
    }

    override fun delete(account: String) {
        values.remove(account)
    }
}

/** 对称加解密；密文自带解密所需的全部参数（IV）。 */
interface SecretCipher {
    fun encrypt(plain: ByteArray): ByteArray

    fun decrypt(sealed: ByteArray): ByteArray
}

/**
 * AES-256-GCM：输出 = 12 字节 IV ‖ 密文+tag。IV 由 Cipher 自己生成
 * （Android Keystore 的密钥默认拒绝调用方指定 IV）。密钥按需取（Keystore 密钥首次使用时才生成）。
 */
class AesGcmCipher(private val key: () -> SecretKey) : SecretCipher {
    override fun encrypt(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val iv = cipher.iv
        check(iv.size == IV_BYTES) { "unexpected GCM IV length ${iv.size}" }
        return iv + cipher.doFinal(plain)
    }

    override fun decrypt(sealed: ByteArray): ByteArray {
        require(sealed.size > IV_BYTES) { "ciphertext too short" }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
        return cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
    }

    private companion object {
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}

/**
 * 加密后存进 [KeyValueStore] 的机密存储：键 = `service/account`，值 = Base64(IV ‖ 密文)。
 * 对应 iOS 的 KeychainSecretStore（service 固定、account = 电脑 id）。
 * 解不开（密钥丢失 / 数据被改）按读取失败抛错，[TokenVault.token] 会当作「没有令牌」→ 提示重新配对。
 */
class EncryptedSecretStore(
    private val store: KeyValueStore,
    private val cipher: SecretCipher,
    val service: String = DEFAULT_SERVICE,
) : SecretStore {
    fun storageKey(account: String): String = "$service/$account"

    override fun read(account: String): String? {
        val stored = store.string(storageKey(account)) ?: return null
        return guarded("read") { String(cipher.decrypt(Base64.getDecoder().decode(stored)), Charsets.UTF_8) }
    }

    override fun write(value: String, account: String) {
        val sealed = guarded("write") { cipher.encrypt(value.toByteArray(Charsets.UTF_8)) }
        store.set(storageKey(account), Base64.getEncoder().encodeToString(sealed))
    }

    override fun delete(account: String) {
        store.remove(storageKey(account))
    }

    private inline fun <T> guarded(op: String, body: () -> T): T =
        try {
            body()
        } catch (e: Exception) {
            // 只带类型名：异常信息可能含密钥别名等实现细节
            throw SecretStoreError("$op: ${e.javaClass.simpleName}", e)
        }

    companion object {
        const val DEFAULT_SERVICE = "com.ccpanes.android.device-token"
    }
}

/** 设备令牌保管：按电脑 id 存取 `ccp_dev_…`。 */
class TokenVault(val store: SecretStore) {
    fun token(computerId: String): String? =
        runCatching { store.read(computerId) }.getOrNull()?.takeIf { it.isNotEmpty() }

    @Throws(SecretStoreError::class)
    fun save(token: String, computerId: String) = store.write(token, computerId)

    fun remove(computerId: String) {
        runCatching { store.delete(computerId) }
    }
}
