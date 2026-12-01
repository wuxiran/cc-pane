package com.ccpanes.local

import com.ccpanes.core.AesGcmCipher
import com.ccpanes.core.EncryptedSecretStore
import com.ccpanes.core.MemoryKeyValueStore
import com.ccpanes.core.MemorySecretStore
import java.io.File
import java.net.SocketTimeoutException
import java.nio.file.Files
import java.time.Instant
import java.util.concurrent.TimeUnit
import javax.crypto.KeyGenerator
import kotlin.coroutines.cancellation.CancellationException
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okio.Buffer
import org.junit.Test

// 手机本地会话（docs/112 §6）：SSE 分帧、两种协议解码、请求构建、持久化、密钥只进密钥库、导入解码。
// 对应 iOS `CCPanesTests/LocalLLMTests.swift`；末尾的 LLMClientHttpTests 是 Android 补的真实 HTTP（MockWebServer）用例。

internal fun tempDir(): File = Files.createTempDirectory("local-tests-").toFile()

internal fun bodyJson(request: Request): JsonObject {
    val buffer = Buffer()
    request.body!!.writeTo(buffer)
    return Json.parseToJsonElement(buffer.readUtf8()).jsonObject
}

class SSEParserTests {
    @Test
    fun splitChunksCRLFAndMultibyte() {
        val parser = SSEParser()
        val raw = "event: message_start\r\ndata: {\"a\":\"你好\"}\r\n\r\n: comment\n\ndata: line1\ndata: line2\n\n"
        val bytes = raw.toByteArray(Charsets.UTF_8)
        val events = mutableListOf<SSEEvent>()
        // 每 3 字节一片：切开 CRLF、切开中文的 UTF-8 序列
        for (start in bytes.indices step 3) {
            events += parser.feed(bytes, start, minOf(3, bytes.size - start))
        }
        events += parser.finish()
        assertEquals(
            listOf(
                SSEEvent(event = "message_start", data = "{\"a\":\"你好\"}"),
                SSEEvent(event = null, data = "line1\nline2"),
            ),
            events,
        )
    }

    @Test
    fun finishFlushesUnterminatedEvent() {
        val parser = SSEParser()
        assertTrue(parser.feed("data: [DONE]").isEmpty())
        assertEquals(listOf(SSEEvent(event = null, data = "[DONE]")), parser.finish())
    }

    @Test
    fun fieldWithoutSpaceAndUnknownFields() {
        val parser = SSEParser()
        val events = parser.feed("id: 1\nretry: 10\ndata:x\n\n")
        assertEquals(listOf(SSEEvent(event = null, data = "x")), events)
    }
}

class StreamDecoderTests {
    @Test
    fun anthropicFullStream() {
        val decoder = AnthropicStreamDecoder()
        val deltas = mutableListOf<LLMDelta>()
        for (data in listOf(
            """{"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_read_input_tokens":5,"output_tokens":1}}}""",
            """{"type":"ping"}""",
            """{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"嗯"}}""",
            """{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}}""",
            """{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}""",
            """{"type":"message_stop"}""",
        )) {
            deltas += decoder.decode(SSEEvent(event = null, data = data))
        }
        assertEquals(
            listOf(
                LLMDelta.Model("claude-opus-5-5"), LLMDelta.Usage(input = 15, output = 1), LLMDelta.Thinking("嗯"),
                LLMDelta.Text("Hi"), LLMDelta.Stop("end_turn"), LLMDelta.Usage(input = null, output = 7),
            ),
            deltas,
        )
        assertTrue(decoder.finished)
    }

    @Test
    fun anthropicErrorEvent() {
        val decoder = AnthropicStreamDecoder()
        val error = assertFailsWith<LLMError> {
            decoder.decode(SSEEvent(event = "error", data = """{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"""))
        }
        assertEquals(LLMError.Api(type = "overloaded_error", detail = "Overloaded"), error)
        assertContains(error.errorDescription, "过载")
    }

    @Test
    fun openAIStreamWithUsageAndDone() {
        val decoder = OpenAIStreamDecoder()
        val deltas = mutableListOf<LLMDelta>()
        for (data in listOf(
            """{"model":"gpt-x","choices":[{"delta":{"role":"assistant","content":""}}]}""",
            """{"model":"gpt-x","choices":[{"delta":{"reasoning_content":"想"}}]}""",
            """{"model":"gpt-x","choices":[{"delta":{"content":"你好"},"finish_reason":null}]}""",
            """{"model":"gpt-x","choices":[{"delta":{},"finish_reason":"stop"}]}""",
            """{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":4}}""",
            "[DONE]",
        )) {
            deltas += decoder.decode(SSEEvent(event = null, data = data))
        }
        assertEquals(
            listOf(
                LLMDelta.Model("gpt-x"), LLMDelta.Thinking("想"), LLMDelta.Text("你好"), LLMDelta.Stop("stop"),
                LLMDelta.Usage(input = 3, output = 4),
            ),
            deltas,
        )
        assertTrue(decoder.finished)
    }

    @Test
    fun openAIErrorPayload() {
        val decoder = OpenAIStreamDecoder()
        val error = assertFailsWith<LLMError> {
            decoder.decode(SSEEvent(event = null, data = """{"error":{"message":"bad model","type":"invalid_request_error"}}"""))
        }
        assertEquals(LLMError.Api(type = "invalid_request_error", detail = "bad model"), error)
    }

    @Test
    fun errorMessagesAreChinese() {
        assertEquals("API Key 无效或已过期（401）", LLMError.Http(status = 401, detail = "").errorDescription)
        assertEquals("API Key 无效或已过期（401）", LLMError.Http(status = 401, detail = "").message)
        assertEquals(LLMError.Timeout, LLMError.from(SocketTimeoutException("timeout")))
        assertEquals(LLMError.Cancelled, LLMError.from(CancellationException("stop")))
        assertEquals(LLMError.Cancelled, LLMError.from(java.io.IOException("Canceled")))
        assertEquals("nope", LLMError.message("""{"error":{"message":"nope"}}""".toByteArray()))
        assertEquals("", LLMError.message("<html>502</html>".toByteArray()))
    }
}

class LLMClientTests {
    private fun request(
        kind: LLMProtocol,
        baseURL: String,
        text: String,
    ) = LLMRequest(kind = kind, baseURL = baseURL, apiKey = "k", model = "m", turns = listOf(LLMRequest.Turn(LocalMessage.Role.User, text)))

    @Test
    fun endpoints() {
        assertEquals("https://api.anthropic.com/v1/messages", LLMClient.endpoint(LLMProtocol.Anthropic, "https://api.anthropic.com/").toString())
        assertEquals("https://relay.x/v1/messages", LLMClient.endpoint(LLMProtocol.Anthropic, "https://relay.x/v1").toString())
        assertEquals(
            "https://api.openai.com/v1/chat/completions",
            LLMClient.endpoint(LLMProtocol.OpenAIChat, "https://api.openai.com/v1").toString(),
        )
        assertEquals(
            "https://x/v1/chat/completions",
            LLMClient.endpoint(LLMProtocol.OpenAIChat, "https://x/v1/chat/completions").toString(),
        )
        assertEquals("https://a.b/v1/models", LLMClient.modelsEndpoint(LLMProtocol.Anthropic, "https://a.b").toString())
        assertEquals("https://a.b/v1/models", LLMClient.modelsEndpoint(LLMProtocol.OpenAIChat, "https://a.b/v1").toString())
        assertFailsWith<LLMError> { LLMClient.endpoint(LLMProtocol.Anthropic, "not a url") }
        assertFailsWith<LLMError> { LLMClient.endpoint(LLMProtocol.Anthropic, "ftp://x") }
    }

    @Test
    fun anthropicRequestShape() {
        val request = LLMClient.makeRequest(
            LLMRequest(
                kind = LLMProtocol.Anthropic, baseURL = "https://api.anthropic.com", apiKey = "sk-a", model = "claude-opus-5-5",
                system = "be brief", turns = listOf(LLMRequest.Turn(LocalMessage.Role.User, "hi")),
            ),
        )
        assertEquals("POST", request.method)
        assertEquals("https://api.anthropic.com/v1/messages", request.url.toString())
        assertEquals("sk-a", request.header("x-api-key"))
        assertEquals("2023-06-01", request.header("anthropic-version"))
        assertEquals("application/json", request.header("Content-Type"))
        assertEquals("text/event-stream", request.header("Accept"))
        assertNull(request.header("Authorization"), "官方域名只带 x-api-key")
        val body = bodyJson(request)
        assertEquals("be brief", body["system"]?.jsonPrimitive?.content)
        assertEquals(true, body["stream"]?.jsonPrimitive?.boolean)
        assertEquals("claude-opus-5-5", body["model"]?.jsonPrimitive?.content)
        assertEquals(JsonPrimitive(8192), body["max_tokens"])
        assertEquals("""[{"content":"hi","role":"user"}]""", body["messages"].toString())
        assertNull(body["temperature"])
        assertEquals(setOf("max_tokens", "messages", "model", "stream", "system"), body.keys)

        val relay = LLMClient.makeRequest(
            LLMRequest(kind = LLMProtocol.Anthropic, baseURL = "https://relay.example", apiKey = "sk-r", model = "m", turns = emptyList()),
        )
        assertEquals("Bearer sk-r", relay.header("Authorization"), "中转站同时带 Bearer")
        assertFalse(bodyJson(relay).containsKey("system"))
    }

    @Test
    fun openAIRequestShape() {
        val request = LLMClient.makeRequest(
            LLMRequest(
                kind = LLMProtocol.OpenAIChat, baseURL = "https://api.openai.com/v1", apiKey = "sk-o", model = "gpt",
                system = "sys",
                turns = listOf(
                    LLMRequest.Turn(LocalMessage.Role.User, "q"),
                    LLMRequest.Turn(LocalMessage.Role.Assistant, "a"),
                    LLMRequest.Turn(LocalMessage.Role.User, "q2"),
                ),
            ),
        )
        assertEquals("Bearer sk-o", request.header("Authorization"))
        assertNull(request.header("x-api-key"))
        val body = bodyJson(request)
        val messages = body["messages"] as JsonArray
        assertEquals(listOf("system", "user", "assistant", "user"), messages.map { it.jsonObject["role"]!!.jsonPrimitive.content })
        assertEquals(true, body["stream_options"]?.jsonObject?.get("include_usage")?.jsonPrimitive?.boolean)
        assertNull(body["max_tokens"])
        assertEquals(setOf("messages", "model", "stream", "stream_options"), body.keys)
    }

    @Test
    fun missingKeyThrows() {
        val error = assertFailsWith<LLMError> {
            LLMClient.makeRequest(
                LLMRequest(kind = LLMProtocol.Anthropic, baseURL = "https://a.b", apiKey = "", model = "m", turns = emptyList()),
            )
        }
        assertEquals(LLMError.MissingKey, error)
    }

    @Test
    fun requestDescriptionRedactsKey() {
        val request = LLMRequest(kind = LLMProtocol.Anthropic, baseURL = "https://a.b", apiKey = "sk-secret", model = "m", turns = emptyList())
        assertFalse("sk-secret" in request.toString())
    }

    @Test
    fun streamsThroughMockForBothProtocols() = runBlocking {
        val client = MockLLMProtocol.client()
        for ((kind, base) in listOf(LLMProtocol.Anthropic to "https://mock.llm", LLMProtocol.OpenAIChat to "https://mock.llm/v1")) {
            var text = ""
            var usage = LLMUsage()
            client.stream(request(kind, base, "测试")).collect { delta ->
                if (delta is LLMDelta.Text) text += delta.text
                if (delta is LLMDelta.Usage) usage = usage.merge(delta.input, delta.output)
            }
            assertContains(text, "你说的是：「测试」", message = "$kind: $text")
            assertContains(text, "```kotlin")
            assertNotNull(usage.outputTokens)
        }
    }

    @Test
    fun httpErrorAndStreamErrorMapping() = runBlocking<Unit> {
        val client = MockLLMProtocol.client()
        val unauthorized = assertFailsWith<LLMError>("应当抛出 401") {
            client.stream(request(LLMProtocol.Anthropic, "https://mock.llm", "#401")).collect()
        }
        assertEquals(LLMError.Http(status = 401, detail = "invalid x-api-key"), unauthorized)
        val overloaded = assertFailsWith<LLMError>("应当抛出流内错误") {
            client.stream(request(LLMProtocol.OpenAIChat, "https://mock.llm/v1", "#overloaded")).collect()
        }
        assertEquals(LLMError.Api(type = "overloaded_error", detail = "Overloaded"), overloaded)
    }

    @Test
    fun listModelsThroughMock() = runBlocking {
        val models = MockLLMProtocol.client().listModels(LLMProtocol.Anthropic, "https://mock.llm", "k")
        assertEquals(listOf(LocalModel("mock-model-a", "Mock A"), LocalModel("mock-model-b")), models)
    }

    @Test
    fun parseModels() {
        val models = LLMClient.parseModels("""{"data":[{"id":"a","display_name":"A"},{"id":""},{"id":"b"}]}""".toByteArray())
        assertEquals(listOf(LocalModel(id = "a", label = "A"), LocalModel(id = "b", label = null)), models)
        assertFailsWith<LLMError> { LLMClient.parseModels("[]".toByteArray()) }
    }
}

class LocalStoreTests {
    @Test
    fun secretStoreUsesDedicatedServiceAndEncrypts() {
        // iOS 断言 Keychain service 与 ThisDeviceOnly；Android 对应：独立 service 前缀 + 落盘的是密文
        val backing = MemoryKeyValueStore()
        val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val store = EncryptedSecretStore(backing, AesGcmCipher { key }, service = LocalProviderStore.keychainService)
        assertEquals("com.ccpanes.android.llm-key/p1", store.storageKey("p1"))
        store.write("sk-plain", "p1")
        assertEquals(setOf("com.ccpanes.android.llm-key/p1"), backing.all.keys)
        assertFalse(backing.all.values.any { "sk-plain" in it })
        assertEquals("sk-plain", store.read("p1"))
    }

    @Test
    fun providerKeysNeverHitTheFile() {
        val dir = tempDir()
        val secrets = MemorySecretStore()
        val store = LocalProviderStore(directory = dir, secrets = secrets)
        val provider = LocalProvider(
            id = "p1", name = "Relay", kind = LLMProtocol.Anthropic, baseURL = "https://relay.x",
            models = listOf(LocalModel(id = "m1")),
        )
        store.save(provider, apiKey = "  sk-super-secret  ")
        assertEquals("sk-super-secret", secrets.all["p1"])
        val file = store.fileURL.readText()
        assertFalse("sk-super-secret" in file)
        assertContains(file, "Relay")

        val reloaded = LocalProviderStore(directory = dir, secrets = secrets)
        assertEquals(listOf("p1"), reloaded.providers.map { it.id })
        assertEquals(LLMProtocol.Anthropic, reloaded.providers[0].kind)
        assertTrue(reloaded.hasKey("p1"))
        assertEquals("sk-super-secret", reloaded.apiKey("p1"))

        reloaded.save(provider, apiKey = null) // 不改密钥
        assertEquals("sk-super-secret", secrets.all["p1"])
        reloaded.save(provider, apiKey = "") // 空串 = 清除
        assertNull(secrets.all["p1"])
        assertFalse(reloaded.hasKey("p1"))
        reloaded.save(provider, apiKey = "sk-again")
        reloaded.delete("p1")
        assertNull(secrets.all["p1"])
        assertTrue(reloaded.providers.isEmpty())
    }

    @Test
    fun importDecodingAndUpsert() {
        val payload = Json.decodeFromString(ProviderExportPayload.serializer(), payloadJSON)
        assertEquals(2, payload.providers.size)
        assertEquals("anthropic", payload.providers[0].protocolKind)
        assertFalse("sk-relay" in payload.toString())
        assertFalse("sk-relay" in payload.providers[0].toString())

        val secrets = MemorySecretStore()
        val store = LocalProviderStore(directory = tempDir(), secrets = secrets)
        val first = store.importPayload(payload, computerId = "c1", computerName = "Mac mini")
        assertEquals(listOf("My Relay", "OAI"), first.added)
        assertEquals("Bedrock", first.skipped.firstOrNull()?.name)
        val relay = assertNotNull(store.providers.firstOrNull { it.originId == "relay" })
        assertEquals(LLMProtocol.Anthropic, relay.kind)
        assertEquals("Mac mini", relay.sourceComputer)
        assertEquals("c1", relay.sourceComputerId)
        assertEquals("claude-opus-5-5", relay.defaultModelId)
        assertEquals("sk-relay", secrets.all[relay.id])
        assertEquals(LLMProtocol.OpenAIChat, store.providers.firstOrNull { it.originId == "oai" }?.kind)

        // 同一台电脑再导入一次：覆盖不新增
        val second = store.importPayload(payload, computerId = "c1", computerName = "Mac mini")
        assertEquals(listOf("My Relay", "OAI"), second.updated)
        assertEquals(2, store.providers.size)
        assertFalse("sk-" in store.fileURL.readText())

        // 另一台同名电脑（地址簿 id 不同）：新增，不串
        val other = store.importPayload(payload, computerId = "c2", computerName = "Mac mini")
        assertEquals(listOf("My Relay", "OAI"), other.added)
        assertEquals(4, store.providers.size)
    }

    @Test
    fun exportClientRequestAndErrorMapping() {
        val target = ProviderImportTarget(id = "c1", name = "Mac", baseURL = "http://192.168.1.2:18080".toHttpUrl(), token = "ccp_dev_abc")
        val request = ProviderExportClient.request(target, code = "123 456")
        assertEquals("http://192.168.1.2:18080/api/providers/export", request.url.toString())
        assertEquals("POST", request.method)
        assertEquals("Bearer ccp_dev_abc", request.header("Authorization"))
        assertEquals("""{"code":"123456"}""", bodyJson(request).toString())
        assertEquals(ProviderImportError.InvalidCode, assertFailsWith<ProviderImportError> { ProviderExportClient.request(target, code = "12") })
        assertEquals(
            ProviderImportError.InsecureAddress,
            assertFailsWith<ProviderImportError> {
                ProviderExportClient.request(target.copy(baseURL = "http://example.com".toHttpUrl()), code = "123456")
            },
        )
        assertFalse("ccp_dev_abc" in target.toString())

        fun mapped(status: Int, body: String): ProviderImportError? =
            try {
                ProviderExportClient.parse(status, body.toByteArray())
                null
            } catch (e: ProviderImportError) {
                e
            }
        assertEquals(ProviderImportError.WrongCode(attemptsLeft = 3), mapped(400, """{"code":"EXPORT_CODE_INVALID","attemptsLeft":3}"""))
        assertEquals(ProviderImportError.Expired, mapped(410, """{"code":"EXPORT_CODE_EXPIRED"}"""))
        assertEquals(ProviderImportError.Locked, mapped(429, """{"code":"EXPORT_CODE_LOCKED"}"""))
        assertEquals(ProviderImportError.RateLimited, mapped(429, """{"code":"EXPORT_RATE_LIMITED"}"""))
        assertEquals(ProviderImportError.NeedsPairing, mapped(403, """{"code":"DEVICE_TOKEN_REQUIRED"}"""))
        assertEquals(ProviderImportError.ReadOnly, mapped(403, """{"code":"READ_ONLY"}"""))
        assertEquals(ProviderImportError.DesktopNotRunning, mapped(503, """{"code":"ACP_HOST_UNAVAILABLE"}"""))
        assertEquals(ProviderImportError.Unsupported, mapped(404, ""))
        assertEquals(ProviderImportError.TokenRejected, mapped(401, ""))
        assertEquals(ProviderImportError.Server(200, "响应格式不对"), mapped(200, "{}"))
        assertEquals("导出码不正确（还可再试 3 次）", ProviderImportError.WrongCode(3).errorDescription)
        assertNull(mapped(200, payloadJSON))
    }

    private suspend fun awaitIdle(chats: LocalChatStore, id: String) {
        repeat(800) { if (chats.isGenerating(id)) delay(25) }
    }

    @Test
    fun chatLifecyclePersistsAndStreams() = runBlocking<Unit> {
        val dir = tempDir()
        val providers = LocalProviderStore(directory = dir, secrets = MemorySecretStore())
        providers.save(
            LocalProvider(
                id = "p", name = "Mock", kind = LLMProtocol.Anthropic, baseURL = "https://mock.llm",
                models = listOf(LocalModel(id = "claude-opus-5-5")),
            ),
            apiKey = "k",
        )
        val chats = LocalChatStore(File(dir, "chats"), providers, MockLLMProtocol.client(), scope = this)
        val chat = chats.create(providerId = "p", modelId = "claude-opus-5-5")
        assertTrue(chats.send(chat.id, "  帮我写一段很长很长的标题测试文字，超过二十四个字符的那种  \n第二行"))
        assertFalse(chats.send(chat.id, "再来"), "生成中不能再发")
        assertTrue(chats.listItems.first().isGenerating)
        awaitIdle(chats, chat.id)
        assertFalse(chats.isGenerating(chat.id))

        val done = assertNotNull(chats.chat(chat.id))
        assertTrue(done.title.startsWith("帮我写一段很长很长的标题测试文字"))
        assertTrue(done.title.endsWith("…"))
        val reply = assertNotNull(done.messages.lastOrNull())
        assertEquals(LocalMessage.Role.Assistant, reply.role)
        assertContains(reply.text, "模拟回复")
        assertNull(reply.error)
        assertEquals(42, reply.usage?.inputTokens)
        assertEquals(87, reply.usage?.outputTokens)
        assertEquals("end_turn", reply.stopReason)
        assertEquals(LLMUsage(42, 87), done.totalUsage)

        // 落盘 + 重载（写盘在后台串行队列上，先等落地）
        chats.flushPersistence()
        val reloaded = LocalChatStore(File(dir, "chats"), providers, MockLLMProtocol.client(), scope = this)
        assertEquals(2, reloaded.chat(chat.id)?.messages?.size)
        assertEquals(reply, reloaded.chat(chat.id)?.messages?.last())
        assertEquals(LocalChatListItem.computerId, reloaded.listItems.firstOrNull()?.computerId)
        assertEquals("Mock", reloaded.listItems.firstOrNull()?.providerName)
        assertFalse("\"k\"" in reloaded.fileURL(chat.id).readText())

        reloaded.rename(chat.id, "改过的名字")
        assertEquals("改过的名字", reloaded.chat(chat.id)?.title)
        reloaded.delete(chat.id)
        assertNull(reloaded.chat(chat.id))
        reloaded.flushPersistence()
        assertFalse(reloaded.fileURL(chat.id).exists())
    }

    @Test
    fun errorThenRetryAndCancel() = runBlocking<Unit> {
        val dir = tempDir()
        val providers = LocalProviderStore(directory = dir, secrets = MemorySecretStore())
        providers.save(
            LocalProvider(
                id = "p", name = "Mock", kind = LLMProtocol.OpenAIChat, baseURL = "https://mock.llm/v1",
                models = listOf(LocalModel(id = "gpt-mock")),
            ),
            apiKey = "k",
        )
        val chats = LocalChatStore(File(dir, "chats"), providers, MockLLMProtocol.client(), scope = this)
        val chat = chats.create(providerId = "p", modelId = "gpt-mock")
        chats.send(chat.id, "#401")
        awaitIdle(chats, chat.id)
        assertTrue(chats.chat(chat.id)?.messages?.lastOrNull()?.error?.contains("401") == true)
        assertTrue(chats.listItems.firstOrNull()?.hasError == true)

        // 重试：丢掉失败的那条助手消息重新生成（提示词没变，仍是 401），消息数不变
        chats.retry(chat.id)
        assertTrue(chats.isGenerating(chat.id))
        awaitIdle(chats, chat.id)
        assertEquals(2, chats.chat(chat.id)?.messages?.size)
        assertTrue(chats.chat(chat.id)?.messages?.lastOrNull()?.error?.contains("401") == true)

        // 失败那轮的用户消息会与下一条合并进历史；停止用另开的对话验证
        val slow = chats.create(providerId = "p", modelId = "gpt-mock")
        chats.send(slow.id, "#slow 慢一点")
        delay(300)
        chats.cancel(slow.id)
        awaitIdle(chats, slow.id)
        val last = chats.chat(slow.id)?.messages?.lastOrNull()
        assertEquals(true, last?.cancelled, "$last")
        assertNull(last?.error)
    }

    @Test
    fun missingKeyAndDeletedProviderFailImmediately() = runBlocking<Unit> {
        val dir = tempDir()
        val providers = LocalProviderStore(directory = dir, secrets = MemorySecretStore())
        providers.save(LocalProvider(id = "p", name = "NoKey", kind = LLMProtocol.Anthropic, baseURL = "https://mock.llm"))
        val chats = LocalChatStore(File(dir, "chats"), providers, MockLLMProtocol.client(), scope = this)
        val chat = chats.create(providerId = "p", modelId = "m")
        assertTrue(chats.send(chat.id, "hi"))
        assertFalse(chats.isGenerating(chat.id))
        assertEquals(LLMError.MissingKey.errorDescription, chats.chat(chat.id)?.messages?.last()?.error)

        providers.delete("p")
        chats.retry(chat.id)
        assertContains(chats.chat(chat.id)?.messages?.last()?.error ?: "", "供应商已删除")
        assertEquals("未知供应商", chats.listItems.first().providerName)
    }

    @Test
    fun normalizeMergesConsecutiveUserTurns() {
        val user = LocalMessage.Role.User
        val turns = LocalChatStore.normalize(
            listOf(LLMRequest.Turn(user, "a"), LLMRequest.Turn(user, "b"), LLMRequest.Turn(LocalMessage.Role.Assistant, "c")),
        )
        assertEquals(listOf(LLMRequest.Turn(user, "a\n\nb"), LLMRequest.Turn(LocalMessage.Role.Assistant, "c")), turns)
    }

    @Test
    fun autoTitle() {
        assertEquals("hello world", LocalChat.autoTitle("\n\n  hello   world \nnext"))
        assertEquals(LocalChat.untitled, LocalChat.autoTitle("   "))
    }

    @Test
    fun modelsRoundTripThroughJson() {
        val chat = LocalChat(providerId = "p", modelId = "m").copy(
            messages = listOf(
                LocalMessage(role = LocalMessage.Role.User, text = "q", createdAt = Instant.parse("2026-11-27T10:00:00Z")),
                LocalMessage(role = LocalMessage.Role.Assistant, text = "a", usage = LLMUsage(1, 2), cancelled = true),
            ),
        )
        val text = LocalStorage.json.encodeToString(LocalChat.serializer(), chat)
        assertContains(text, "\"role\": \"user\"")
        assertContains(text, "\"createdAt\": \"2026-11-27T10:00:00Z\"")
        assertEquals(chat, LocalStorage.json.decodeFromString(LocalChat.serializer(), text))
        assertEquals("a", chat.preview)
    }

    @Test
    fun defaultSelectionPrefersLastUsedThenFirstKeyed() = runBlocking<Unit> {
        val env = LocalEnvironment(root = tempDir(), secrets = MemorySecretStore(), scope = this, isMock = true)
        assertEquals(listOf("mock-claude", "mock-openai"), env.providers.providers.map { it.id })
        assertEquals("claude-opus-5-5", env.defaultSelection()?.model)
        assertEquals("mock-openai", env.defaultSelection(last = "mock-openai")?.provider?.id)
        assertEquals("mock-claude", env.defaultSelection(last = "gone")?.provider?.id)
        env.providers.save(env.providers.provider("mock-claude")!!, apiKey = "")
        assertEquals("mock-openai", env.defaultSelection()?.provider?.id)
    }

    companion object {
        /** 与 Rust `ExportPayload` 的 serde 输出同形（camelCase、`protocol`）。 */
        val payloadJSON = """
            {"version":1,"exportedAt":"2026-11-27T10:00:00+00:00",
             "providers":[
               {"id":"relay","name":"My Relay","providerType":"proxy","protocol":"anthropic","baseUrl":"https://relay.example.com",
                "models":[{"id":"claude-opus-5-5","label":"Opus"}],"defaultModelId":"claude-opus-5-5","apiKey":"sk-relay"},
               {"id":"oai","name":"OAI","providerType":"open_ai","protocol":"openai_chat","baseUrl":"https://oai.example.com/v1",
                "models":[],"apiKey":"sk-oai"}],
             "skipped":[{"id":"bed","name":"Bedrock","reason":"UNSUPPORTED_TYPE"}]}
        """.trimIndent()
    }
}

/** Android 补充：经真实 socket（MockWebServer）走一遍 OkHttp 流式读、HTTP 错误、`stream_options` 降级重试与取消。 */
class LLMClientHttpTests {
    private val client = LLMClient(OkHttpClient.Builder().readTimeout(10, TimeUnit.SECONDS).build())

    private fun request(kind: LLMProtocol, baseURL: String, text: String = "hi") =
        LLMRequest(kind = kind, baseURL = baseURL, apiKey = "sk-test", model = "m", turns = listOf(LLMRequest.Turn(LocalMessage.Role.User, text)))

    private fun sse(body: String, chunk: Int = 7) = MockResponse.Builder()
        .code(200)
        .addHeader("Content-Type", "text/event-stream")
        .chunkedBody(body, chunk)
        .build()

    @Test
    fun anthropicStreamOverHttp() = runBlocking<Unit> {
        MockWebServer().use { server ->
            server.enqueue(sse(MockLLMProtocol.anthropicSSE("你好，世界 👋", overloaded = false)))
            server.start()
            val base = server.url("/").toString()
            val deltas = client.stream(request(LLMProtocol.Anthropic, base)).toList()
            assertEquals("你好，世界 👋", deltas.filterIsInstance<LLMDelta.Text>().joinToString("") { it.text })
            assertContains(deltas, LLMDelta.Model("claude-opus-5-5"))
            assertContains(deltas, LLMDelta.Stop("end_turn"))
            assertContains(deltas, LLMDelta.Usage(input = null, output = 87))

            val recorded = server.takeRequest()
            assertEquals("POST", recorded.method)
            assertEquals("/v1/messages", recorded.url.encodedPath)
            assertEquals("sk-test", recorded.headers["x-api-key"])
            assertEquals("2023-06-01", recorded.headers["anthropic-version"])
            assertEquals("Bearer sk-test", recorded.headers["Authorization"])
            assertEquals("text/event-stream", recorded.headers["Accept"])
            assertEquals("application/json", recorded.headers["Content-Type"])
            assertEquals(
                """{"max_tokens":8192,"messages":[{"content":"hi","role":"user"}],"model":"m","stream":true}""",
                recorded.body?.utf8(),
            )
        }
    }

    @Test
    fun httpErrorsAreMapped() = runBlocking<Unit> {
        MockWebServer().use { server ->
            server.enqueue(
                MockResponse.Builder().code(401)
                    .body("""{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}""").build(),
            )
            server.enqueue(MockResponse.Builder().code(529).body("<html>overloaded</html>").build())
            server.enqueue(MockResponse.Builder().code(200).addHeader("Content-Type", "text/event-stream").body("").build())
            server.enqueue(sse(MockLLMProtocol.anthropicSSE("x", overloaded = true)))
            server.start()
            val base = server.url("/").toString()
            val flow = { client.stream(request(LLMProtocol.Anthropic, base)) }
            assertEquals(LLMError.Http(401, "invalid x-api-key"), assertFailsWith<LLMError> { flow().collect() })
            val overloaded = assertFailsWith<LLMError> { flow().collect() }
            assertEquals(LLMError.Http(529, ""), overloaded)
            assertContains(overloaded.errorDescription, "过载")
            assertEquals(LLMError.EmptyResponse, assertFailsWith<LLMError> { flow().collect() })
            assertEquals(LLMError.Api("overloaded_error", "Overloaded"), assertFailsWith<LLMError> { flow().collect() })
        }
    }

    @Test
    fun openAIRetriesWithoutStreamOptionsOn400() = runBlocking<Unit> {
        MockWebServer().use { server ->
            server.enqueue(
                MockResponse.Builder().code(400).body("""{"error":{"message":"Unrecognized request argument: stream_options"}}""").build(),
            )
            server.enqueue(sse(MockLLMProtocol.openAISSE("ok", overloaded = false)))
            server.start()
            val base = server.url("/v1").toString()
            val deltas = client.stream(request(LLMProtocol.OpenAIChat, base)).toList()
            assertEquals("ok", deltas.filterIsInstance<LLMDelta.Text>().joinToString("") { it.text })
            assertContains(deltas, LLMDelta.Usage(input = 31, output = 64))
            val first = server.takeRequest()
            val second = server.takeRequest()
            assertEquals("/v1/chat/completions", first.url.encodedPath)
            assertEquals("Bearer sk-test", first.headers["Authorization"])
            assertContains(first.body!!.utf8(), "stream_options")
            assertFalse("stream_options" in second.body!!.utf8())
        }
    }

    @Test
    fun unreachableServerIsNetworkError() = runBlocking<Unit> {
        val server = MockWebServer()
        server.start()
        val base = server.url("/").toString()
        server.close()
        val error = assertFailsWith<LLMError> { client.stream(request(LLMProtocol.Anthropic, base)).collect() }
        assertTrue(error is LLMError.Network, "$error")
    }

    @Test
    fun cancellingTheCollectorCancelsTheCall() = runBlocking<Unit> {
        MockWebServer().use { server ->
            // 服务端每秒只吐 16 字节：正常读完要几十秒
            server.enqueue(
                MockResponse.Builder().code(200).addHeader("Content-Type", "text/event-stream")
                    .body(MockLLMProtocol.anthropicSSE("慢".repeat(200), overloaded = false))
                    .throttleBody(16, 1, TimeUnit.SECONDS)
                    .build(),
            )
            server.start()
            val base = server.url("/").toString()
            var received = 0
            val job = CoroutineScope(Dispatchers.Default).launch {
                client.stream(request(LLMProtocol.Anthropic, base)).collect { received++ }
            }
            delay(1500)
            withTimeout(5_000) { job.cancelAndJoin() }
            assertTrue(job.isCancelled)
            // 取消后连接被关闭：没有活动连接残留
            delay(200)
            assertEquals(0, client.client.connectionPool.connectionCount() - client.client.connectionPool.idleConnectionCount())
        }
    }
}
