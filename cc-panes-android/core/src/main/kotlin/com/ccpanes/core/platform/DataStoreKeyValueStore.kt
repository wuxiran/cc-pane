package com.ccpanes.core.platform

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStoreFile
import com.ccpanes.core.CoreLog
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.LogRedaction
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking

/**
 * [KeyValueStore] 的 DataStore（Preferences）实现：读走内存缓存（同步，对应 UserDefaults 的用法），
 * 写先改缓存、再按顺序异步落盘。
 *
 * 首次读取会阻塞到文件读完；启动时先在后台 `preload()` 可以避免卡主线程。
 * 同一个文件全进程只能有一个 DataStore：用 [DataStoreKeyValueStore.open] 取（按文件名复用实例）。
 */
class DataStoreKeyValueStore(
    private val dataStore: DataStore<Preferences>,
    scope: CoroutineScope,
) : KeyValueStore {
    private sealed interface Op {
        class Put(val key: String, val value: String?) : Op
        class Barrier(val done: CompletableDeferred<Unit>) : Op
    }

    private val queue = Channel<Op>(Channel.UNLIMITED)

    private val cache: ConcurrentHashMap<String, String> by lazy {
        runBlocking { readAll() }
    }

    init {
        scope.launch {
            for (op in queue) {
                when (op) {
                    is Op.Barrier -> op.done.complete(Unit)
                    is Op.Put -> try {
                        dataStore.edit { prefs ->
                            val key = stringPreferencesKey(op.key)
                            if (op.value == null) prefs.remove(key) else prefs[key] = op.value
                        }
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        // 落盘失败不影响本次运行（缓存里已有新值）
                        CoreLog.error(TAG, "persist failed error=${LogRedaction.describe(e)}")
                    }
                }
            }
        }
    }

    private suspend fun readAll(): ConcurrentHashMap<String, String> {
        val prefs = try {
            dataStore.data.first()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            CoreLog.error(TAG, "load failed error=${LogRedaction.describe(e)}")
            return ConcurrentHashMap()
        }
        val map = ConcurrentHashMap<String, String>()
        for ((key, value) in prefs.asMap()) if (value is String) map[key.name] = value
        return map
    }

    /** 提前把文件读进缓存（在后台调度器上调）。 */
    fun preload() {
        cache.size
    }

    /** 等到此前的写入全部落盘（进后台前 / 测试里用）。 */
    suspend fun flush() {
        val done = CompletableDeferred<Unit>()
        queue.send(Op.Barrier(done))
        done.await()
    }

    override fun string(key: String): String? = cache[key]

    override fun set(key: String, value: String?) {
        if (value == null) cache.remove(key) else cache[key] = value
        queue.trySend(Op.Put(key, value))
    }

    companion object {
        private const val TAG = "key-value-store"
        private val instances = ConcurrentHashMap<String, DataStoreKeyValueStore>()

        /** 非机密设置（地址簿、偏好…）的默认文件名。 */
        const val DEFAULT_NAME = "ccpanes"

        /** 密文（设备令牌等）单独一个文件，见 [keystoreSecretStore]。 */
        const val SECRETS_NAME = "ccpanes-secrets"

        fun open(context: Context, name: String = DEFAULT_NAME): DataStoreKeyValueStore =
            instances.computeIfAbsent(name) {
                val app = context.applicationContext
                val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
                DataStoreKeyValueStore(
                    PreferenceDataStoreFactory.create(scope = scope) { app.preferencesDataStoreFile(name) },
                    scope,
                )
            }
    }
}
