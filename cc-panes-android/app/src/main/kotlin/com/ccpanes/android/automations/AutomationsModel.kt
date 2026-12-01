package com.ccpanes.android.automations

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.AcpEngineInfo
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * 一台电脑上的定时任务（桌面 `AutomationsWorkspace.tsx` 的数据部分）。
 * 列表 + 引擎 + 每个任务的最近一次运行（列表行状态）+ 选中任务的运行历史。
 *
 * 状态是 Compose 快照状态；挂起函数请在主调度器上调用。
 *
 * @param scope `request…` 入口起的任务所在的作用域（离开详情页也要跑完：乐观更新的回滚、运行后的补拉）。
 */
class AutomationsModel(
    private val scope: CoroutineScope,
    private var api: APIClient?,
) {
    var defs by mutableStateOf<List<AutomationDef>>(emptyList())
        private set
    var engines by mutableStateOf<List<AcpEngineInfo>>(emptyList())
        private set

    /** 每个任务最近一次运行（列表「最近状态」）。 */
    var lastRuns by mutableStateOf<Map<String, AutomationRun>>(emptyMap())
        private set
    var runs by mutableStateOf<List<AutomationRun>>(emptyList())
        private set
    var loaded by mutableStateOf(false)
        private set
    var loadError by mutableStateOf<String?>(null)
        private set
    var actionError by mutableStateOf<String?>(null)
    var notice by mutableStateOf<String?>(null)
    var saving by mutableStateOf(false)
        private set

    /** 电脑连上 / 换地址后换客户端（页面可能先于连接打开）。 */
    fun attach(next: APIClient?) {
        if (next === api) return
        api = next
        loaded = false
    }

    val defaultEngineId: String
        get() = engines.firstOrNull { it.available }?.id ?: engines.firstOrNull()?.id ?: ""

    fun engineLabel(id: String): String = engines.firstOrNull { it.id == id }?.label ?: id

    suspend fun reload() {
        val api = api
        if (api == null) {
            loadError = "电脑未连接"
            loaded = true
            return
        }
        try {
            val list = api.automations()
            defs = list
            loadError = null
            loadLastRuns(api, list.map { it.id })
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            loadError = describe(e)
        }
        if (engines.isEmpty()) engines = attempt { api.automationEngines() } ?: emptyList()
        loaded = true
    }

    private suspend fun loadLastRuns(api: APIClient, ids: List<String>) {
        val pairs = coroutineScope {
            ids.map { id -> async { id to attempt { api.automationRuns(id).firstOrNull() } } }.awaitAll()
        }
        lastRuns = pairs.mapNotNull { (id, run) -> run?.let { id to it } }.toMap()
    }

    suspend fun loadRuns(id: String?) {
        val api = api
        if (id == null || api == null) {
            runs = emptyList()
            return
        }
        runs = attempt { api.automationRuns(id) } ?: emptyList()
        runs.firstOrNull()?.let { lastRuns = lastRuns + (id to it) }
    }

    /** 保存；成功返回保存后的定义。 */
    suspend fun save(draft: AutomationDraft): AutomationDef? {
        val api = api ?: return null
        saving = true
        try {
            val saved = api.saveAutomation(draft.def)
            upsert(saved)
            return saved
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            actionError = describe(e)
            return null
        } finally {
            saving = false
        }
    }

    suspend fun setEnabled(def: AutomationDef, enabled: Boolean) {
        val api = api ?: return
        // 乐观更新：开关立即翻转，失败再回滚。
        upsert(def.copy(enabled = enabled))
        try {
            upsert(api.setAutomationEnabled(def.id, enabled))
        } catch (e: CancellationException) {
            upsert(def)
            throw e
        } catch (e: Exception) {
            upsert(def)
            actionError = describe(e)
        }
    }

    suspend fun runNow(id: String) {
        val api = api ?: return
        try {
            api.runAutomationNow(id)
            notice = "已开始运行"
            // 派发是异步的：稍后拉一次历史，让「运行中 / 已跳过」尽快出现。
            delay(2.seconds)
            loadRuns(id)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            actionError = describe(e)
        }
    }

    // 非挂起入口（界面回调用；任务挂在模型的作用域上，不随页面离开而取消）

    fun requestSetEnabled(def: AutomationDef, enabled: Boolean): Job = scope.launch { setEnabled(def, enabled) }

    fun requestRunNow(id: String): Job = scope.launch { runNow(id) }

    fun requestSave(draft: AutomationDraft, onSaved: (AutomationDef) -> Unit): Job =
        scope.launch { save(draft)?.let(onSaved) }

    private fun upsert(def: AutomationDef) {
        val index = defs.indexOfFirst { it.id == def.id }
        defs = if (index >= 0) defs.toMutableList().also { it[index] = def } else listOf(def) + defs
    }

    companion object {
        fun describe(error: Throwable): String {
            if (error is APIError.Http) {
                if (error.code == 503) return "电脑端 CC-Panes 没有运行，无法管理定时任务"
                if (error.code == 404 && error.detail.isEmpty()) return "电脑端 CC-Panes 版本较旧，不支持远程管理定时任务"
            }
            if (error is APIError.Forbidden && error.detail.contains("read-only")) {
                return "电脑开启了远程只读，不能修改定时任务"
            }
            return error.message ?: error.toString()
        }
    }
}

/** `try?` 的协程版：取消照常向上抛，其余异常得到 null。 */
private suspend fun <T> attempt(body: suspend () -> T): T? =
    try {
        body()
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        null
    }
