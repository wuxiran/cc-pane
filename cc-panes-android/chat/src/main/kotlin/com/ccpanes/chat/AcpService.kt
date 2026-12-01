package com.ccpanes.chat

import com.ccpanes.core.APIClient
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import kotlinx.coroutines.flow.Flow
import kotlinx.serialization.json.JsonElement

/**
 * 「对话」后端抽象：真实实现走 cc-panes-web 的 `/api/acp/…` + `/ws/acp/{chatId}`
 * （[AcpClient]），调试用进程内 mock（[MockAcpService]）。Bot 通讯录转发等也实现这个接口。
 */
interface AcpService {
    suspend fun engines(): List<AcpEngineInfo>
    suspend fun chats(): List<AcpChatSummary>
    suspend fun history(): List<AcpHistoryEntry>
    suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?): AcpChatSnapshot

    /** 当前快照 + lastSeq（契约：`{snapshot,lastSeq}` 嵌套形状；不改动正文，仅用于头部信息）。 */
    suspend fun detail(chatId: String): AcpChatDetail

    /** promptId：客户端生成，服务端写进 `user_prompt` 事件，用来按 id 抵消本地回显。 */
    suspend fun prompt(chatId: String, text: String, promptId: String)

    /**
     * 带图片的 prompt（ACP image 块在前、text 块在后，同桌面 buildPromptBlocks）。
     * 默认实现：不支持图片的服务（Bot 通讯录转发）只接纯文本，带图明确报错而不是丢图。
     */
    suspend fun prompt(chatId: String, text: String, images: List<PromptImage>, promptId: String) {
        if (images.isNotEmpty()) throw AcpError.Other("这个对话不支持发送图片")
        prompt(chatId, text, promptId)
    }

    suspend fun cancel(chatId: String)
    suspend fun setMode(chatId: String, modeId: String)
    suspend fun setModel(chatId: String, modelId: String)

    /** ACP Session Config Options（`POST …/config {configId,value}`）。 */
    suspend fun setConfigOption(chatId: String, configId: String, value: String)
    suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?)
    suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement)
    suspend fun stop(chatId: String)

    /** 打开事件流（afterSeq 续传）。流结束 = 连接关闭，最后一帧为 [AcpFrame.Closed]；取消收集即断开。 */
    fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame>

    /**
     * 换引擎（`POST /api/acp/handoff`）：在同一目录用目标引擎新建对话，回交接摘要（dryRun 只取预览）。
     * 默认实现：不支持换引擎的服务（Bot 通讯录转发）。
     */
    suspend fun handoff(
        sourceChatId: String,
        targetEngineId: String,
        items: List<JsonElement>,
        dryRun: Boolean,
    ): ChatHandoffResult = throw AcpError.Other("这个对话不支持切换引擎")

    /** 带交接摘要的 prompt：摘要作为第一个 text 块，其后同普通 prompt（桌面 submitReservedPrompt）。 */
    suspend fun prompt(chatId: String, text: String, images: List<PromptImage>, promptId: String, context: String) {
        throw AcpError.Other("这个对话不支持上下文交接")
    }
}

/** ACP 相关错误：503 电脑端未运行、403 只读，其余沿用 `APIError`。`message` 即给用户看的文案。 */
sealed class AcpError(message: String) : Exception(message) {
    data object HostUnavailable : AcpError("电脑端 CC-Panes 未运行") {
        private fun readResolve(): Any = HostUnavailable
    }

    data class ReadOnly(val detail: String) : AcpError(detail.ifEmpty { "远程只读模式，无法操作对话" })

    /** 未单独映射的 HTTP 状态（404 = 电脑端版本没有 `/api/acp/…`）。按状态码匹配，不比对文案。 */
    data class Http(val status: Int, val detail: String) : AcpError(detail.ifEmpty { "HTTP $status" })

    data class Other(val detail: String) : AcpError(detail)

    val httpStatus: Int? get() = (this as? Http)?.status

    /** 同 iOS `localizedDescription`。 */
    val errorDescription: String get() = message.orEmpty()

    companion object {
        /** 由 HTTP 状态 + 错误体映射。错误体按 `{code,message}` 或 `{error}` 宽松解析。 */
        fun from(status: Int, body: String): AcpError {
            val obj = parseJson(body)
            val code = obj["code"].string ?: obj["error"].string
            val message = obj["message"].string ?: ""
            if (status == 503 || code == "ACP_HOST_UNAVAILABLE") return HostUnavailable
            if (status == 403 || code == "READ_ONLY") return ReadOnly(message)
            return Http(status, message)
        }
    }
}

/** 调试开关：`mock = true` 时用进程内 mock（iOS 的 `-acpMock YES`）。 */
object AcpEnvironment {
    fun service(api: APIClient, mock: Boolean = false): AcpService =
        if (mock) MockAcpService.shared else AcpClient(api)
}
