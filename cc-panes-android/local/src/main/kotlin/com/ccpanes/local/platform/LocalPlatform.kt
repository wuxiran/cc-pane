package com.ccpanes.local.platform

import android.content.Context
import com.ccpanes.core.MemorySecretStore
import com.ccpanes.core.platform.keystoreSecretStore
import com.ccpanes.local.LLMClient
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.LocalProviderStore
import com.ccpanes.local.LocalStorage
import kotlinx.coroutines.CoroutineScope

/**
 * 真机上的 [LocalEnvironment]（对应 iOS 的 `LocalEnvironment.shared`；App 启动时建一个并往下传）：
 * 数据在 `filesDir/CCPanesLocal/`，API Key 经 Android Keystore 加密后存进密文 DataStore
 * （service [LocalProviderStore.keychainService]）。
 *
 * `mock = true`（对应 iOS 的 `-localMock YES`，只在调试构建里用）：数据落到独立目录 `CCPanesLocal-mock`、
 * 密钥用内存存储、LLM 请求走进程内 SSE 桩。
 *
 * @param scope 主线程作用域（对话生成跑在上面）。
 */
fun localEnvironment(
    context: Context,
    scope: CoroutineScope,
    mock: Boolean = false,
    client: LLMClient? = null,
): LocalEnvironment {
    val app = context.applicationContext
    val root = LocalStorage.defaultRoot(app.filesDir, if (mock) LocalEnvironment.MOCK_ROOT_NAME else LocalStorage.DEFAULT_NAME)
    val secrets = if (mock) MemorySecretStore() else keystoreSecretStore(app, service = LocalProviderStore.keychainService)
    return LocalEnvironment(root = root, secrets = secrets, scope = scope, client = client, isMock = mock)
}
