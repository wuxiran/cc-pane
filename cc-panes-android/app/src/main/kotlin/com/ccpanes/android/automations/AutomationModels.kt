package com.ccpanes.android.automations

import com.ccpanes.core.APIClient
import com.ccpanes.core.AcpEngineInfo
import kotlin.math.roundToInt
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable

/**
 * 定时任务定义（Rust `AutomationDef`，`/api/automations*`，docs/95）。字段与桌面 `web/types/automation.ts` 一致。
 * 后端带 serde default 的字段在旧定义里可能缺失：这里同口径给默认值；编码时全部字段都带上（与 iOS 一致）。
 */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class AutomationDef(
    @EncodeDefault val id: String = "",
    val name: String,
    val prompt: String,
    val cwd: String,
    val workspaceName: String? = null,
    val engineId: String,
    /** 5 字段 cron（分 时 日 月 周）。 */
    val schedule: String,
    @EncodeDefault val enabled: Boolean = true,
    @EncodeDefault val graceMinutes: Int = 10,
    @EncodeDefault val timeoutMinutes: Int = 30,
    @EncodeDefault val autoApprove: Boolean = true,
    @EncodeDefault val createdAt: Long = 0,
    @EncodeDefault val updatedAt: Long = 0,
    /** 下一次到期（unix 毫秒）。 */
    val nextRunAt: Long? = null,
)

/** 一次运行记录（Rust `AutomationRun`）。 */
@Serializable
data class AutomationRun(
    val id: String,
    val automationId: String,
    val scheduledFor: Long,
    val startedAt: Long,
    val finishedAt: Long? = null,
    /** completed | failed | skipped_missed | skipped_overlap */
    val status: String,
    val stopReason: String? = null,
    val detail: String? = null,
) {
    enum class Tone { Success, Danger, Muted }

    val label: String get() = label(status)

    val tone: Tone
        get() = when (status) {
            "completed" -> Tone.Success
            "failed" -> Tone.Danger
            else -> Tone.Muted
        }

    val durationSeconds: Int?
        get() = finishedAt?.let { maxOf(0, ((it - startedAt) / 1000.0).roundToInt()) }

    companion object {
        fun label(status: String): String = when (status) {
            "completed" -> "已完成"
            "failed" -> "失败"
            "skipped_missed" -> "已错过"
            "skipped_overlap" -> "已跳过（上次未结束）"
            else -> status
        }
    }
}

suspend fun APIClient.automations(): List<AutomationDef> = get("/api/automations")

suspend fun APIClient.automation(id: String): AutomationDef = get("/api/automations/$id")

suspend fun APIClient.automationRuns(id: String): List<AutomationRun> = get("/api/automations/$id/runs")

/** 新建（id 为空）走 POST，已有走 PUT——与桌面 `save_automation` 一条命令两种语义对应。 */
suspend fun APIClient.saveAutomation(def: AutomationDef): AutomationDef =
    if (def.id.isEmpty()) {
        send("POST", "/api/automations", def)
    } else {
        send("PUT", "/api/automations/${def.id}", def)
    }

suspend fun APIClient.setAutomationEnabled(id: String, enabled: Boolean): AutomationDef =
    send("POST", "/api/automations/$id/enabled", EnabledBody(enabled))

suspend fun APIClient.runAutomationNow(id: String) {
    send<Unit, Map<String, String>>("POST", "/api/automations/$id/run", emptyMap())
}

/** 引擎列表（任务编辑表单用）。`internal`：`:chat` 的服务有自己的同名接口，避免导入时撞名。 */
internal suspend fun APIClient.automationEngines(): List<AcpEngineInfo> = get("/api/acp/engines")

@Serializable
private data class EnabledBody(val enabled: Boolean)
