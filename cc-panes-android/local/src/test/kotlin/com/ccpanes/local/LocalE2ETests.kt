package com.ccpanes.local

import com.ccpanes.core.AesGcmCipher
import com.ccpanes.core.EncryptedSecretStore
import com.ccpanes.core.MemoryKeyValueStore
import javax.crypto.KeyGenerator
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assume.assumeTrue
import org.junit.Test

/**
 * 供应商导入的端到端（docs/112 §6）。对应 iOS `CCPanesTests/LocalE2ETests.swift`。
 *
 * iOS 那三步（seed / verify / unseed）是配合模拟器 UI 流程、直接读写真实 Keychain 与地址簿的辅助用例；
 * JVM 单测碰不到 Android Keystore / DataStore，这里改成两条：
 * - [importFlowAgainstFakeDesktop]：MockWebServer 扮演电脑端，走完「领取 → 写密钥库 → providers.json 无密钥 → 删除」，默认运行；
 * - [redeemFromDevDesktop]：对本机 dev 桌面（18081）真实领取一次，默认跳过，只在带环境变量时运行：
 *   `LOCAL_E2E_STEP=redeem LOCAL_E2E_TOKEN=ccp_dev_… LOCAL_E2E_CODE=123456 ./gradlew :local:testDebugUnitTest`
 *   （可选 `LOCAL_E2E_ADDRESS`、`LOCAL_E2E_PROVIDER_ID`、`LOCAL_E2E_EXPECT_KEY`）。
 * 令牌 / 密钥只经环境变量传入，断言失败信息里不回显。
 */
class LocalE2ETests {
    private val env: Map<String, String> = System.getenv()

    /** 与真机同一套加密存储（AES-GCM + service 前缀），只是密钥是 JVM 临时生成的、底层是内存键值。 */
    private fun secretStore(backing: MemoryKeyValueStore): EncryptedSecretStore {
        val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        return EncryptedSecretStore(backing, AesGcmCipher { key }, service = LocalProviderStore.keychainService)
    }

    @Test
    fun importFlowAgainstFakeDesktop() = runBlocking<Unit> {
        MockWebServer().use { server ->
            server.enqueue(MockResponse.Builder().code(400).body("""{"code":"EXPORT_CODE_INVALID","attemptsLeft":4}""").build())
            server.enqueue(
                MockResponse.Builder().code(200).addHeader("Content-Type", "application/json").body(LocalStoreTests.payloadJSON).build(),
            )
            server.start()
            val target = ProviderImportTarget(id = "c1", name = "dev-mac (18081)", baseURL = server.url("/"), token = "ccp_dev_e2e")

            val wrong = assertFailsWith<ProviderImportError> { ProviderExportClient.redeem(target, "000000") }
            assertEquals(ProviderImportError.WrongCode(attemptsLeft = 4), wrong)
            val first = server.takeRequest()
            assertEquals("POST", first.method)
            assertEquals("/api/providers/export", first.url.encodedPath)
            assertEquals("Bearer ccp_dev_e2e", first.headers["Authorization"])
            assertEquals("""{"code":"000000"}""", first.body?.utf8())

            val payload = ProviderExportClient.redeem(target, "123-456")
            assertEquals("""{"code":"123456"}""", server.takeRequest().body?.utf8())

            val backing = MemoryKeyValueStore()
            val secrets = secretStore(backing)
            val store = LocalProviderStore(directory = tempDir(), secrets = secrets)
            val summary = store.importPayload(payload, computerId = target.id, computerName = target.name)
            assertEquals(listOf("My Relay", "OAI"), summary.added)
            assertEquals(listOf("Bedrock"), summary.skipped.map { it.name })
            assertContains(summary.skipped.first().reason, "直连")

            val imported = assertNotNull(store.providers.firstOrNull { it.originId == "relay" }, "没有导入的条目")
            assertEquals("dev-mac (18081)", imported.sourceComputer)
            assertEquals(LLMProtocol.Anthropic, imported.kind)
            assertEquals("claude-opus-5-5", imported.defaultModelId)
            assertTrue(store.hasKey(imported.id))
            assertTrue(store.apiKey(imported.id) == "sk-relay", "密钥库里的密钥与导出的不一致")
            // 密钥就在 com.ccpanes.android.llm-key 这个 service 下，且落的是密文
            assertTrue(secrets.storageKey(imported.id) in backing.all.keys)
            assertFalse(backing.all.values.any { "sk-relay" in it })
            val file = store.fileURL.readText()
            assertFalse("sk-relay" in file, "providers.json 不得含密钥")
            assertContains(file, imported.name)

            store.delete(imported.id)
            assertNull(secrets.read(imported.id))
            assertFalse(secrets.storageKey(imported.id) in backing.all.keys)
        }
    }

    @Test
    fun redeemFromDevDesktop() = runBlocking<Unit> {
        assumeTrue("LOCAL_E2E_STEP != redeem", env["LOCAL_E2E_STEP"] == "redeem")
        val token = assertNotNull(env["LOCAL_E2E_TOKEN"], "需要 LOCAL_E2E_TOKEN")
        val code = assertNotNull(env["LOCAL_E2E_CODE"], "需要 LOCAL_E2E_CODE")
        val address = env["LOCAL_E2E_ADDRESS"] ?: "http://127.0.0.1:18081"
        val target = ProviderImportTarget(id = "e2e", name = "dev-mac (18081)", baseURL = address.toHttpUrl(), token = token)
        val payload = ProviderExportClient.redeem(target, code)

        val backing = MemoryKeyValueStore()
        val secrets = secretStore(backing)
        val store = LocalProviderStore(directory = tempDir(), secrets = secrets)
        val summary = store.importPayload(payload, computerId = target.id, computerName = target.name)
        assertTrue(summary.added.isNotEmpty(), "没有导入任何条目")
        val imported = env["LOCAL_E2E_PROVIDER_ID"]?.let { id ->
            assertNotNull(store.providers.firstOrNull { it.originId == id }, "没有导入的条目")
        } ?: store.providers.first()
        assertNotNull(imported.sourceComputer)
        assertTrue(store.hasKey(imported.id))
        env["LOCAL_E2E_EXPECT_KEY"]?.let { expected ->
            assertTrue(store.apiKey(imported.id) == expected, "密钥库里的密钥与导出的不一致")
            assertFalse(expected in store.fileURL.readText(), "providers.json 不得含密钥")
            assertFalse(backing.all.values.any { expected in it }, "密钥库落盘的应是密文")
        }
        println("E2E_REDEEM_OK providers=${store.providers.size} providerId=${imported.id} service=${LocalProviderStore.keychainService}")
    }
}
