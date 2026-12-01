package com.ccpanes.core

import java.util.concurrent.ConcurrentHashMap

/**
 * 非机密键值存储（对应 iOS 的 UserDefaults）：同步读写，值一律是字符串。
 * Android 实现见 `platform.DataStoreKeyValueStore`（内存缓存 + DataStore 异步落盘），单测用 [MemoryKeyValueStore]。
 */
interface KeyValueStore {
    fun string(key: String): String?

    /** `value == null` 即删除。 */
    fun set(key: String, value: String?)

    fun bool(key: String): Boolean = string(key) == "true"

    fun setBool(key: String, value: Boolean) = set(key, value.toString())

    fun remove(key: String) = set(key, null)
}

/** 内存实现（单测 / 预览）。 */
class MemoryKeyValueStore(initial: Map<String, String> = emptyMap()) : KeyValueStore {
    private val values = ConcurrentHashMap(initial)

    val all: Map<String, String> get() = values.toMap()

    override fun string(key: String): String? = values[key]

    override fun set(key: String, value: String?) {
        if (value == null) values.remove(key) else values[key] = value
    }
}
