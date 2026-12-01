package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import kotlinx.serialization.json.JsonElement

// 对话页的纯派生逻辑（不依赖 Android / Compose，可 JVM 单测）：输入区会话控件、底栏折叠、版式尺寸、
// 渲染分组、回合排版、打不开时的文案、会话栏状态。界面在 `ui/`。

/**
 * 合并模型选择器里「权限模式」的显示名（同桌面 ChatSessionControls 把模式并入模型选择器）。
 * 原始 id（如 `default`）直接展示会让人困惑，已知的 Claude 模式换成中文友好名。
 */
object ComposerSessionPicker {
    val knownModeNames: Map<String, String> = mapOf(
        "default" to "默认权限",
        "acceptEdits" to "自动接受编辑",
        "plan" to "计划模式",
        "bypassPermissions" to "跳过权限确认",
    )

    /** 已知 id → 友好名；否则快照里的 `name`（非空）；再否则 id。 */
    fun modeName(id: String, choices: List<AcpChoice>): String {
        knownModeNames[id]?.let { return it }
        val name = choices.firstOrNull { it.id == id }?.name?.trim().orEmpty()
        return name.ifEmpty { id }
    }
}

data class ChatPickerChoice(val id: String, val name: String, val description: String? = null)

/**
 * 输入区底栏的一组单选（模型 / 档位 / 权限模式 / 其余 select 配置项）。
 * @param symbol 图标语义名（`sliders` / `cpu` / `brain` / `gauge` / `gear`），界面映射成具体图标。
 */
data class ChatPickerGroup(
    val target: Target,
    val title: String,
    val symbol: String,
    val current: String?,
    val choices: List<ChatPickerChoice>,
) {
    sealed interface Target {
        data object Mode : Target
        data object Model : Target
        data class Config(val configId: String) : Target
    }

    val id: String
        get() = when (target) {
            Target.Mode -> "mode"
            Target.Model -> "model"
            is Target.Config -> "config:" + target.configId
        }

    val currentName: String? get() = choices.firstOrNull { it.id == current }?.name ?: current
}

/**
 * 输入区底栏的会话控件（对齐桌面 `ChatSessionControls`）：
 * - 合并模型选择器：模型 + 推理档位（`thought_level` 配置项）+ 底部权限模式；触发器文字带上模式友好名
 *   （「Opus · 默认权限」，不再单独露出 `default` 这种原始 id）；
 * - 其余 select 配置项各一个紧凑下拉。
 * 纯 UI 层派生：只读 [AcpChatSnapshot]（含 raw 里的 `description`，Core 模型没带），不改数据层。
 */
data class ChatSessionControls(
    val model: ChatPickerGroup? = null,
    val effort: ChatPickerGroup? = null,
    val mode: ChatPickerGroup? = null,
    val extras: List<ChatPickerGroup> = emptyList(),
) {
    val isEmpty: Boolean get() = model == null && effort == null && mode == null && extras.isEmpty()

    /** 模型按钮的文字：「模型 · 档位」（桌面 ChatModelPicker 触发器同款）。 */
    val modelLabel: String?
        get() = listOfNotNull(model?.currentName, effort?.currentName).takeIf { it.isNotEmpty() }?.joinToString(" · ")

    /** 合并选择器触发器文字：「模型 · 档位 · 权限模式」（缺哪段省哪段；模式未选时不占位）。 */
    val pickerLabel: String?
        get() = listOfNotNull(model?.currentName, effort?.currentName, mode?.currentName)
            .takeIf { it.isNotEmpty() }?.joinToString(" · ")

    /** 底栏是否显示合并选择器（只有模式时也显示，模式不再只能从「+」里找）。 */
    val hasPicker: Boolean get() = model != null || effort != null || mode != null

    companion object {
        fun from(snapshot: AcpChatSnapshot?): ChatSessionControls {
            if (snapshot == null) return ChatSessionControls()
            val raw = snapshot.raw
            val modeDescriptions = descriptions(raw["modes"]["availableModes"], "id")
            val modelDescriptions = descriptions(raw["models"]["availableModels"], "modelId")
            val modes = snapshot.modes
            val models = snapshot.models

            // legacy modes / models 优先（Core 已据此隐藏同类别的 configOptions，切换走 setMode / setModel）
            var mode: ChatPickerGroup? = null
            var model: ChatPickerGroup? = null
            if (modes.isNotEmpty()) {
                mode = ChatPickerGroup(
                    target = ChatPickerGroup.Target.Mode, title = "权限模式", symbol = "sliders",
                    current = snapshot.currentModeId,
                    choices = modes.map {
                        ChatPickerChoice(it.id, ComposerSessionPicker.modeName(it.id, modes), modeDescriptions[it.id])
                    },
                )
            }
            if (models.isNotEmpty()) {
                model = ChatPickerGroup(
                    target = ChatPickerGroup.Target.Model, title = "模型", symbol = "cpu",
                    current = snapshot.currentModelId,
                    choices = models.map { ChatPickerChoice(it.id, it.name, modelDescriptions[it.id]) },
                )
            }

            var effort: ChatPickerGroup? = null
            val extras = mutableListOf<ChatPickerGroup>()
            val rawConfigs = raw["configOptions"].array ?: emptyList()
            for (option in snapshot.configOptions) {
                if (option.choices.isEmpty()) continue
                val rawOption = rawConfigs.firstOrNull { (it["id"].string ?: it["configId"].string) == option.configId }
                val optionDescriptions = descriptions(rawOption["options"], "value")
                val group = ChatPickerGroup(
                    target = ChatPickerGroup.Target.Config(option.configId),
                    title = if (option.category == "thought_level") "思维深度" else option.name,
                    symbol = symbol(option.category),
                    current = option.currentValue,
                    choices = option.choices.map { ChatPickerChoice(it.id, it.name, optionDescriptions[it.id]) },
                )
                when {
                    option.category == "mode" && mode == null -> mode = friendlyMode(group)
                    option.category == "model" && model == null -> model = group
                    option.category == "thought_level" && effort == null -> effort = group
                    else -> extras += group
                }
            }
            return ChatSessionControls(model = model, effort = effort, mode = mode, extras = extras)
        }

        /** 配置项形式的模式：同样换成友好名、标题统一为「权限模式」。 */
        private fun friendlyMode(group: ChatPickerGroup): ChatPickerGroup {
            val plain = group.choices.map { AcpChoice(it.id, it.name) }
            return group.copy(
                title = "权限模式",
                choices = group.choices.map { it.copy(name = ComposerSessionPicker.modeName(it.id, plain)) },
            )
        }

        /** 桌面 ConfigOptionSelectors 的类别图标（语义名）。 */
        fun symbol(category: String?): String = when (category) {
            "mode" -> "sliders"
            "model" -> "cpu"
            "thought_level" -> "brain"
            "model_config" -> "gauge"
            else -> "gear"
        }

        private fun descriptions(list: JsonElement?, key: String): Map<String, String> {
            val out = mutableMapOf<String, String>()
            for (entry in list.array ?: emptyList()) {
                val id = entry[key].string ?: continue
                val text = entry["description"].string?.takeIf { it.isNotBlank() } ?: continue
                out[id] = text
            }
            return out
        }
    }
}

/** 底栏空间不够时怎么收：先把「其余配置项」收进「⋯」，再连模型按钮也收进去——只折叠、不截断文字。 */
enum class ChatToolbarFold {
    /** 模型按钮 + 每个配置项各一个下拉。 */
    Full,

    /** 模型按钮 + 「⋯」（其余配置项）。 */
    ExtrasFolded,

    /** 只有「⋯」（模型 / 档位 / 模式 / 其余配置项都在里面）。 */
    AllFolded;

    /** 「⋯」里该列出的分组（顺序同桌面：模型 → 档位 → 模式 → 其余）。 */
    fun overflowGroups(controls: ChatSessionControls): List<ChatPickerGroup> = when (this) {
        Full -> emptyList()
        ExtrasFolded -> controls.extras
        AllFolded -> listOfNotNull(controls.model, controls.effort, controls.mode) + controls.extras
    }

    companion object {
        /** 按控件内容给出依次尝试的形态（去掉没意义的档）。 */
        fun candidates(controls: ChatSessionControls): List<ChatToolbarFold> {
            val hasModel = controls.hasPicker
            val out = mutableListOf<ChatToolbarFold>()
            if (hasModel || controls.extras.isNotEmpty()) out += Full
            if (hasModel && controls.extras.isNotEmpty()) out += ExtrasFolded
            if (hasModel || controls.extras.isNotEmpty()) out += AllFolded
            return out
        }
    }
}

/** 对话面板的版式尺寸（dp）。桌面以容器宽 540 为界切窄版（`@container agent-chat (max-width: 540px)`）。 */
data class ChatMetrics(val narrow: Boolean) {
    /** 正文列两侧边距（`--agent-chat-gutter` 56；窄 20）。 */
    val gutter: Float get() = if (narrow) 20f else 56f
    val scrollTop: Float get() = if (narrow) 18f else 30f
    val scrollBottom: Float get() = if (narrow) 24f else 36f

    /** 回合间距（reading-column gap 26；窄 20）。 */
    val turnGap: Float get() = if (narrow) 20f else 26f

    /** 用户回合（非首个）额外上边距。 */
    val userTurnExtra: Float get() = 24f

    /** 回合内块间距（gap-4）。 */
    val blockGap: Float get() = 16f
    val proseSize: Float get() = if (narrow) 14f else 15f
    val composerRadius: Float get() = if (narrow) 20f else 24f
    val composerMinInput: Float get() = if (narrow) 54f else 68f
    val userBubbleRatio: Float get() = if (narrow) 0.94f else 0.85f

    companion object {
        const val NARROW_BREAKPOINT = 540f

        /** 未测量（0）时按宽版。 */
        fun forWidth(width: Float): ChatMetrics = ChatMetrics(narrow = width > 0 && width <= NARROW_BREAKPOINT)
    }
}

/** 对话正文列：超宽时封顶居中；气泡最大宽度按列宽比例给（桌面 85% / 窄版 94%）。 */
object ChatColumn {
    /** 正文列最大宽度（不含左右边距）：桌面 `--agent-chat-reading-width: 52rem`。 */
    const val MAX_WIDTH = 832f

    fun bubbleMaxWidth(columnWidth: Float, ratio: Float = 0.85f): Float = columnWidth * ratio
}

/** 头部「全部展开 / 折叠工具卡」信号：seq 变化时各卡置为 expanded。 */
data class ChatToolFold(val seq: Int = 0, val expanded: Boolean = false)

object ChatPaths {
    /** 路径最后一段（兼容 Windows 分隔符与结尾斜杠）。 */
    fun baseName(path: String): String = path.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: path
}

/** 渲染分组：连续的工具调用（同一归属）合进一张「活动」卡，其余条目单独成行。 */
sealed interface ChatRowGroup {
    data class Single(val item: ChatItem) : ChatRowGroup
    data class Tools(val items: List<ChatItem>) : ChatRowGroup

    val id: String
        get() = when (this) {
            is Single -> item.id
            is Tools -> "tools:" + (items.firstOrNull()?.id ?: "")
        }

    val parentToolCallId: String?
        get() = when (this) {
            is Single -> item.parentToolCallId
            is Tools -> items.firstOrNull()?.parentToolCallId
        }

    companion object {
        fun build(items: List<ChatItem>): List<ChatRowGroup> {
            val groups = mutableListOf<ChatRowGroup>()
            for (item in items) {
                if (item.kind !is ChatItemKind.ToolCall) {
                    groups += Single(item)
                    continue
                }
                val last = groups.lastOrNull()
                if (last is Tools && last.items.firstOrNull()?.parentToolCallId == item.parentToolCallId) {
                    groups[groups.lastIndex] = Tools(last.items + item)
                } else {
                    groups += Tools(listOf(item))
                }
            }
            return groups
        }
    }
}

/**
 * 回合排版（桌面 ChatTurnView / reading-column）：回合间距 26（窄 20），用户回合再 +24，回合内块间距 16；
 * 助手回合结束处挂一行 meta（复制本轮回复）。
 */
class ChatTurnLayout(val groups: List<ChatRowGroup>, val generating: Boolean = false) {
    fun spacing(before: Int, metrics: ChatMetrics): Float {
        if (before <= 0 || before >= groups.size) return 0f
        if (isUser(groups[before])) return metrics.turnGap + metrics.userTurnExtra
        if (isUser(groups[before - 1])) return metrics.turnGap
        return metrics.blockGap
    }

    /** `index` 处若是一个助手回合的最后一组，返回该回合的正文（用于复制）；回合仍在生成 / 没有正文时为 null。 */
    fun replyEnding(index: Int): String? {
        if (index < 0 || index >= groups.size || isUser(groups[index])) return null
        val isLast = index == groups.size - 1
        if (if (isLast) generating else !isUser(groups[index + 1])) return null
        val texts = ArrayDeque<String>()
        var cursor = index
        while (cursor >= 0 && !isUser(groups[cursor])) {
            val item = (groups[cursor] as? ChatRowGroup.Single)?.item
            val kind = item?.kind
            if (item != null && item.parentToolCallId == null && kind is ChatItemKind.Assistant) texts.addFirst(kind.text)
            cursor -= 1
        }
        return texts.joinToString("\n\n").trim().ifEmpty { null }
    }

    /** 思考块流式时自带状态行，不再叠「正在生成…」。 */
    val showsGenerating: Boolean
        get() {
            val kind = (groups.lastOrNull() as? ChatRowGroup.Single)?.item?.kind
            return !(kind is ChatItemKind.Thought && !kind.done)
        }

    companion object {
        fun isUser(group: ChatRowGroup): Boolean = group is ChatRowGroup.Single && group.item.kind is ChatItemKind.User
    }
}

/**
 * 对话打不开时的文案。404 只说明「电脑端此刻没有这个 chatId 的活会话」，分两种：
 * - 电脑端布局里还有这个 Agent 标签：多半是标签还停在选引擎页（从没开始），或电脑端重启后还没重新打开——
 *   这是「还没开始」，不是「不存在」。后端 `POST /api/acp/chats` 只能新建自带 id 的会话，
 *   不能替桌面标签启动它，所以不给「开始对话」，只说明去电脑上开始、再「重新连接」。
 * - 没有对应标签：才是真的不在了，沿用原文案。
 */
data class ChatUnavailableCopy(
    val title: String,
    val message: String,
    /** 图标语义名：`chat`（还没开始）/ `error`。 */
    val symbol: String,
    val offersReconnect: Boolean,
) {
    companion object {
        fun resolve(message: String, notFound: Boolean, desktopTabExists: Boolean): ChatUnavailableCopy {
            if (notFound && desktopTabExists) {
                return ChatUnavailableCopy(
                    title = "这个对话还没开始",
                    message = "电脑端的这个 Agent 标签还没有启动对话（可能还停在选择引擎的页面，或电脑端重启后还没重新打开它）。" +
                        "在电脑上开始对话后，点「重新连接」即可在这里继续。",
                    symbol = "chat",
                    offersReconnect = true,
                )
            }
            return ChatUnavailableCopy(title = "无法打开对话", message = message, symbol = "error", offersReconnect = false)
        }
    }
}

/** 会话栏状态：生成中 = spinner + 文案；其余 = 状态点（+ 非就绪时的短文案）。 */
data class ChatHeaderStatus(val tone: Tone, val text: String?) {
    enum class Tone { Ok, Busy, Warn, Idle, Error }

    companion object {
        fun of(link: AcpChatSession.Link, phase: AcpChatPhase): ChatHeaderStatus = when (link) {
            AcpChatSession.Link.Live -> when (phase) {
                AcpChatPhase.Generating -> ChatHeaderStatus(Tone.Busy, "正在思考…")
                AcpChatPhase.Ready -> ChatHeaderStatus(Tone.Ok, null)
                AcpChatPhase.Starting -> ChatHeaderStatus(Tone.Warn, "启动中")
                AcpChatPhase.Exited -> ChatHeaderStatus(Tone.Idle, "已结束")
                AcpChatPhase.Failed -> ChatHeaderStatus(Tone.Error, "失败")
                is AcpChatPhase.Other -> ChatHeaderStatus(Tone.Idle, phase.raw.ifEmpty { null })
            }
            AcpChatSession.Link.Connecting -> ChatHeaderStatus(Tone.Warn, "连接中")
            AcpChatSession.Link.Reconnecting -> ChatHeaderStatus(Tone.Warn, "重连中")
            AcpChatSession.Link.Suspended -> ChatHeaderStatus(Tone.Idle, "已暂停")
            AcpChatSession.Link.HostUnavailable -> ChatHeaderStatus(Tone.Error, "电脑端未运行")
            is AcpChatSession.Link.Failed -> ChatHeaderStatus(Tone.Error, "连接失败")
        }
    }
}
