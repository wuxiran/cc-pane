package com.ccpanes.android.tabschedules

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.APIClient
import java.time.Instant
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * 一台电脑上全部标签的定时任务（docs/127）。随电脑连接常驻：行上的时钟标记、关闭会话前的提醒都读它。
 *
 * 状态是 Compose 快照状态；挂起函数请在主调度器上调用。
 *
 * @param scope 写操作挂在这里：面板关掉也要跑完。
 */
class TabSchedulesModel(
    private val scope: CoroutineScope,
    private val api: APIClient,
    private val now: () -> Instant = Instant::now,
) {
    var schedules by mutableStateOf<List<TabSchedule>>(emptyList())
        private set

    /** 电脑有没有这组接口：拉到过一次列表才算有；旧版（404 且无契约 code）没有，入口全部隐藏。 */
    var available by mutableStateOf(false)
        private set
    var loadError by mutableStateOf<Throwable?>(null)
        private set
    var actionError by mutableStateOf<Throwable?>(null)
        private set
    var saving by mutableStateOf(false)
        private set

    private var unsupported = false
    private var lastReload: Instant? = null

    /** 每次写操作 +1：写之前发出的列表请求回来时已经过时，丢掉。 */
    private var revision = 0

    fun of(target: TabScheduleTarget): List<TabSchedule> = schedules.filter(target::owns)

    /** 还会触发的（时钟标记与关闭提醒）。 */
    fun active(target: TabScheduleTarget): List<TabSchedule> = schedules.filter { it.active && target.owns(it) }

    /** 常驻刷新用：有接口时 15 秒一次，旧版电脑 5 分钟才再问一次。 */
    suspend fun reloadIfDue() {
        val interval = if (unsupported) UNSUPPORTED_SECONDS else RELOAD_SECONDS
        val last = lastReload
        if (last != null && now() < last.plusSeconds(interval)) return
        reload()
    }

    /** 重新连上电脑（可能刚升级过）：下一轮立即拉。 */
    fun markDue() {
        lastReload = null
    }

    suspend fun reload() {
        lastReload = now()
        val started = revision
        try {
            val list = api.tabSchedules()
            available = true
            unsupported = false
            loadError = null
            if (started == revision) schedules = list
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (e is TabScheduleError && e.isUnsupported) {
                unsupported = true
                available = false
                schedules = emptyList()
                loadError = null
            } else {
                loadError = e
            }
        }
    }

    /** 新建（草稿没有 id）或修改；成功返回 true。 */
    suspend fun save(draft: TabScheduleDraft, target: TabScheduleTarget): Boolean {
        if (saving) return false
        saving = true
        try {
            return write {
                val id = draft.id
                upsert(if (id == null) api.createTabSchedule(draft.request(target)) else api.updateTabSchedule(id, draft.request(null)))
            }
        } finally {
            saving = false
        }
    }

    suspend fun setEnabled(schedule: TabSchedule, enabled: Boolean): Boolean =
        write { upsert(api.setTabScheduleEnabled(schedule.id, enabled)) }

    suspend fun runNow(id: String): Boolean = write { upsert(api.runTabSchedule(id)) }

    suspend fun delete(id: String): Boolean = write {
        try {
            api.deleteTabSchedule(id)
        } catch (e: TabScheduleError) {
            if (e.code != TabScheduleError.NOT_FOUND) throw e // 已经不在了 = 删成了
        }
        remove(id)
    }

    suspend fun preview(draft: TabScheduleDraft): TabSchedulePreview = api.previewTabSchedule(draft.rule, draft.options)

    fun clearActionError() {
        actionError = null
    }

    // 非挂起入口（界面回调用）

    fun requestReload(): Job = scope.launch { reload() }

    fun requestSave(draft: TabScheduleDraft, target: TabScheduleTarget, onSaved: () -> Unit): Job =
        scope.launch { if (save(draft, target)) onSaved() }

    fun requestSetEnabled(schedule: TabSchedule, enabled: Boolean): Job = scope.launch { setEnabled(schedule, enabled) }

    fun requestRunNow(id: String): Job = scope.launch { runNow(id) }

    fun requestDelete(id: String): Job = scope.launch { delete(id) }

    private suspend fun write(body: suspend () -> Unit): Boolean {
        revision += 1
        return try {
            body()
            true
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            actionError = e
            // 电脑上已经删掉了：重新拉一次，免得那一行一直留着
            if (e is TabScheduleError && e.code == TabScheduleError.NOT_FOUND) reload()
            false
        } finally {
            revision += 1
        }
    }

    private fun upsert(schedule: TabSchedule) {
        val index = schedules.indexOfFirst { it.id == schedule.id }
        schedules = if (index >= 0) schedules.toMutableList().also { it[index] = schedule } else schedules + schedule
    }

    private fun remove(id: String) {
        schedules = schedules.filter { it.id != id }
    }

    private companion object {
        const val RELOAD_SECONDS = 15L
        const val UNSUPPORTED_SECONDS = 300L
    }
}
