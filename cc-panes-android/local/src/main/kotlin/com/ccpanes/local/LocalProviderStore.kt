package com.ccpanes.local

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.SecretStore
import java.io.File
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.time.Instant
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/**
 * 本地数据落盘：`<files>/CCPanesLocal/`（不用键值存储——对话可能很大）。原子写（临时文件 + rename）。
 * 目录由调用方给（App 传 `context.filesDir` 下的目录，见 `platform.localEnvironment`；单测传临时目录）。
 */
object LocalStorage {
    const val DEFAULT_NAME = "CCPanesLocal"

    fun defaultRoot(filesDir: File, name: String = DEFAULT_NAME): File = File(filesDir, name)

    fun ensureDirectory(directory: File) {
        directory.mkdirs()
    }

    val json: Json = Json {
        prettyPrint = true
        ignoreUnknownKeys = true
        explicitNulls = false
        encodeDefaults = true
    }

    @Throws(Exception::class)
    fun <T> write(serializer: KSerializer<T>, value: T, file: File) {
        val parent = file.absoluteFile.parentFile
        if (parent != null) ensureDirectory(parent)
        val data = json.encodeToString(serializer, value).toByteArray(Charsets.UTF_8)
        val temp = File(parent, ".${file.name}.${System.nanoTime()}.tmp")
        try {
            temp.writeBytes(data)
            try {
                Files.move(temp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            } catch (e: AtomicMoveNotSupportedException) {
                Files.move(temp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING)
            }
        } finally {
            temp.delete()
        }
    }

    fun <T> read(serializer: KSerializer<T>, file: File): T? =
        runCatching { json.decodeFromString(serializer, file.readText(Charsets.UTF_8)) }.getOrNull()
}

/**
 * 本机供应商：元数据在 `providers.json`，API Key 只在密钥库
 * （[SecretStore]，service [keychainService]，account = 供应商 id；真机是 Keystore 加密后落盘，密钥不可导出、不随备份迁移）。
 * 在主线程上使用（与 iOS 的 `@MainActor` 同口径）。
 */
class LocalProviderStore(directory: File, private val secrets: SecretStore) {
    var providers: List<LocalProvider> by mutableStateOf(emptyList())
        private set

    /** 有密钥的供应商 id（避免每次渲染读密钥库）。 */
    var keyed: Set<String> by mutableStateOf(emptySet())
        private set
    var lastError: String? by mutableStateOf(null)
        private set

    val fileURL: File = File(directory, "providers.json")

    init {
        reload()
    }

    @Serializable
    data class FileFormat(
        val version: Int = 1,
        val providers: List<LocalProvider>,
    )

    fun reload() {
        providers = LocalStorage.read(FileFormat.serializer(), fileURL)?.providers ?: emptyList()
        keyed = providers.map { it.id }.filter { !readKey(it).isNullOrEmpty() }.toSet()
    }

    fun provider(id: String): LocalProvider? = providers.firstOrNull { it.id == id }

    fun hasKey(id: String): Boolean = id in keyed

    /** 读密钥（发请求前调用）。不缓存在内存里。 */
    fun apiKey(id: String): String? = readKey(id)?.takeIf { it.isNotEmpty() }

    private fun readKey(id: String): String? = runCatching { secrets.read(id) }.getOrNull()

    /** 新增 / 更新。`apiKey == null` 表示不改密钥；空串表示清除。 */
    @Throws(Exception::class)
    fun save(provider: LocalProvider, apiKey: String? = null) {
        val saved = provider.copy(name = provider.name.trim(), baseURL = provider.baseURL.trim(), updatedAt = Instant.now())
        if (apiKey != null) {
            val trimmed = apiKey.trim()
            if (trimmed.isEmpty()) {
                secrets.delete(saved.id)
                keyed = keyed - saved.id
            } else {
                secrets.write(trimmed, saved.id)
                keyed = keyed + saved.id
            }
        }
        val next = providers.toMutableList()
        val index = next.indexOfFirst { it.id == saved.id }
        if (index >= 0) next[index] = saved else next.add(saved)
        persist(next)
    }

    fun delete(id: String) {
        runCatching { secrets.delete(id) }
        keyed = keyed - id
        runCatching { persist(providers.filter { it.id != id }) }
    }

    data class ImportSummary(
        val added: List<String> = emptyList(),
        val updated: List<String> = emptyList(),
        /** (名称, 中文原因) */
        val skipped: List<Skipped> = emptyList(),
    ) {
        data class Skipped(val name: String, val reason: String)
    }

    /**
     * 写入从电脑导出的供应商：同一台电脑（按地址簿 id）的同一条（`originId`）覆盖，否则新增；密钥进密钥库。
     * 电脑名只用于展示——改名或两台同名电脑不影响去重。
     */
    @Throws(Exception::class)
    fun importPayload(payload: ProviderExportPayload, computerId: String, computerName: String): ImportSummary {
        val added = mutableListOf<String>()
        val updated = mutableListOf<String>()
        val skipped = mutableListOf<ImportSummary.Skipped>()
        val next = providers.toMutableList()
        var keyedNext = keyed
        for (exported in payload.providers) {
            val kind = LLMProtocol.fromRawValue(exported.protocolKind)
            if (kind == null) {
                skipped.add(ImportSummary.Skipped(exported.name, "${BuildTarget.deviceNoun}暂不支持该协议"))
                continue
            }
            val existing = next.indexOfFirst { isSameOrigin(it, exported.id, computerId, computerName) }
            val id = if (existing >= 0) next[existing].id else newId()
            val provider = LocalProvider(
                id = id, name = exported.name, kind = kind, baseURL = exported.baseUrl,
                models = exported.models.map { LocalModel(id = it.id, label = it.label) },
                defaultModelId = exported.defaultModelId, sourceComputer = computerName,
                sourceComputerId = computerId, originId = exported.id,
            )
            try {
                secrets.write(exported.apiKey, id)
            } catch (e: Exception) {
                keyed = keyedNext
                throw e
            }
            keyedNext = keyedNext + id
            if (existing >= 0) {
                next[existing] = provider
                updated.add(exported.name)
            } else {
                next.add(provider)
                added.add(exported.name)
            }
        }
        keyed = keyedNext
        skipped += payload.skipped.map { ImportSummary.Skipped(it.name, ProviderExportPayload.reasonLabel(it.reason)) }
        persist(next)
        return ImportSummary(added, updated, skipped)
    }

    private fun persist(next: List<LocalProvider>) {
        try {
            LocalStorage.write(FileFormat.serializer(), FileFormat(providers = next), fileURL)
            providers = next
            lastError = null
        } catch (e: Exception) {
            lastError = "保存供应商失败：${e.message ?: e.javaClass.simpleName}"
            throw e
        }
    }

    companion object {
        /** 密钥库里的 service（iOS 是 Keychain service `com.ccpanes.ios.llm-key`）。 */
        const val keychainService = "com.ccpanes.android.llm-key"

        /** 同一来源：originId 相同且同一台电脑。旧条目没有 `sourceComputerId` 时按名字兜底（本次导入后即补上 id）。 */
        fun isSameOrigin(provider: LocalProvider, originId: String, computerId: String, computerName: String): Boolean {
            if (provider.originId != originId) return false
            provider.sourceComputerId?.let { return it == computerId }
            return provider.sourceComputer == computerName
        }
    }
}
