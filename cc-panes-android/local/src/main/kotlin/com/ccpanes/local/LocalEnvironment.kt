package com.ccpanes.local

import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.SecretStore
import java.io.File
import kotlinx.coroutines.CoroutineScope

/**
 * 本机会话的全局入口：供应商 + 对话两个 store。首页、新建对话、搜索、设置共用这一份
 * （App 启动时用 `platform.localEnvironment(context, scope)` 建一个，往下传）。
 *
 * mock 模式（[isMock]，对应 iOS 的 `-localMock YES`）：LLM 请求走进程内 SSE 桩（[MockLLMProtocol]），
 * 并预置「Mock Claude」（Anthropic）/「Mock OpenAI」两个供应商；消息里带 `#401` / `#overloaded` / `#slow`
 * 可演示错误映射与停止。独立目录与内存密钥由 `platform.localEnvironment` 负责。
 *
 * @param root 数据目录（`providers.json` 与 `chats/`）。
 * @param secrets API Key 的存放处（真机 = Keystore 加密存储，service [LocalProviderStore.keychainService]）。
 * @param scope 生成任务所在的作用域（主线程）。
 */
class LocalEnvironment(
    root: File,
    secrets: SecretStore,
    scope: CoroutineScope,
    client: LLMClient? = null,
    val isMock: Boolean = false,
) {
    val providers: LocalProviderStore = LocalProviderStore(directory = root, secrets = secrets)
    val chats: LocalChatStore = LocalChatStore(
        directory = File(root, "chats"),
        providers = providers,
        client = client ?: if (isMock) MockLLMProtocol.client() else LLMClient(),
        scope = scope,
    )

    init {
        if (isMock) MockLLMProtocol.seed(providers)
    }

    data class Selection(val provider: LocalProvider, val model: String)

    /** 新建本机对话的默认（供应商, 模型）：上次用的 → 第一个有密钥且有模型的。 */
    fun defaultSelection(last: String? = null): Selection? {
        val usable = providers.providers.filter { providers.hasKey(it.id) }
        if (last != null) {
            val provider = usable.firstOrNull { it.id == last }
            val model = provider?.preferredModelId
            if (provider != null && model != null) return Selection(provider, model)
        }
        for (provider in usable) {
            provider.preferredModelId?.let { return Selection(provider, it) }
        }
        return null
    }

    companion object {
        /** 本机对话在 `ChatRoute` 里的 engineId。 */
        const val engineId = "local"

        /** 本机对话的导航路由（与远程对话同一个 [ChatRoute]，computerId 为伪电脑 id）。 */
        fun route(chat: LocalChat): ChatRoute =
            ChatRoute(chatId = chat.id, title = chat.title, engineId = engineId, computerId = LocalChatListItem.computerId)

        fun isLocal(route: ChatRoute): Boolean = route.computerId == LocalChatListItem.computerId

        /** mock 模式的数据目录名。 */
        const val MOCK_ROOT_NAME = "CCPanesLocal-mock"
    }
}
