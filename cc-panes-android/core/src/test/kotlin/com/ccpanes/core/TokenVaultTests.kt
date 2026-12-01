package com.ccpanes.core

import javax.crypto.KeyGenerator
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull

class TokenVaultTests {
    @Test
    fun testVaultStoresPerComputer() {
        val store = MemorySecretStore()
        val vault = TokenVault(store)
        vault.save("ccp_dev_a", "pc-a")
        vault.save("ccp_dev_b", "pc-b")
        assertEquals("ccp_dev_a", vault.token("pc-a"))
        assertEquals("ccp_dev_b", vault.token("pc-b"))
        vault.save("ccp_dev_a2", "pc-a")
        assertEquals("ccp_dev_a2", vault.token("pc-a"), "重新配对覆盖旧令牌")
        vault.remove("pc-a")
        assertNull(vault.token("pc-a"))
        assertEquals(mapOf("pc-b" to "ccp_dev_b"), store.all)
    }

    // 以下对应 iOS 的 Keychain 属性 / 往返测试：Android 上是「加密后落键值存储」，
    // 用软件 AES 密钥代替 Keystore 密钥验证同一条路径。

    private fun softwareCipher(): SecretCipher {
        val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        return AesGcmCipher { key }
    }

    @Test
    fun testEncryptedStoreKeysByServiceAndNeverStoresPlaintext() {
        val backing = MemoryKeyValueStore()
        val store = EncryptedSecretStore(backing, softwareCipher(), service = "svc")
        store.write("ccp_dev_secret", account = "pc")
        assertEquals(setOf("svc/pc"), backing.all.keys)
        assertFalse(backing.all.values.single().contains("ccp_dev"))
        // 每次加密换 IV：同一明文两次落盘的密文不同
        val first = backing.all.values.single()
        store.write("ccp_dev_secret", account = "pc")
        assertNotEquals(first, backing.all.values.single())
    }

    @Test
    fun testEncryptedStoreRoundTrip() {
        val store = EncryptedSecretStore(MemoryKeyValueStore(), softwareCipher())
        store.write("v1", account = "pc")
        assertEquals("v1", store.read("pc"))
        store.write("v2", account = "pc")
        assertEquals("v2", store.read("pc"))
        store.write("令牌 🔑", account = "other")
        assertEquals("令牌 🔑", store.read("other"))
        store.delete("pc")
        assertNull(store.read("pc"))
        store.delete("pc") // 幂等
    }

    @Test
    fun testUndecryptableValueReadsAsMissingToken() {
        val backing = MemoryKeyValueStore()
        EncryptedSecretStore(backing, softwareCipher()).write("ccp_dev_a", account = "pc")
        // 换了密钥（重装 / 密钥丢失）或密文被改：读取报错，TokenVault 当作没有令牌 → 重新配对
        val other = EncryptedSecretStore(backing, softwareCipher())
        assertFailsWith<SecretStoreError> { other.read("pc") }
        assertNull(TokenVault(other).token("pc"))
        backing.set(other.storageKey("pc"), "@@not-base64@@")
        assertFailsWith<SecretStoreError> { other.read("pc") }
    }
}
