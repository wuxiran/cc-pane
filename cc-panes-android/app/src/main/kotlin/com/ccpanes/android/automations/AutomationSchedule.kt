package com.ccpanes.android.automations

import com.ccpanes.core.Workspace
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

/** 日程预设 ↔ 5 字段 cron（桌面 `web/components/settings/automationsCron.ts` 的 Kotlin 版，口径一致）。 */
data class AutomationSchedule(
    val preset: Preset,
    /** HH:MM（daily / weekdays / weekly 用）。 */
    val time: String,
    /** 0-6，周日 = 0（对齐 cron）。 */
    val weekday: Int,
    /** custom 时的原始 cron。 */
    val cron: String,
) {
    enum class Preset(val rawValue: String, val label: String) {
        Hourly("hourly", "每小时"),
        Daily("daily", "每天"),
        Weekdays("weekdays", "工作日"),
        Weekly("weekly", "每周"),
        Custom("custom", "自定义（cron）"),
        ;

        val id: String get() = rawValue
    }

    val cronExpression: String
        get() {
            val parts = time.split(':').filter { it.isNotEmpty() }
            val hour = clamp(parts.getOrNull(0), 0, 23, 9)
            val minute = clamp(parts.getOrNull(1), 0, 59, 0)
            return when (preset) {
                Preset.Hourly -> "0 * * * *"
                Preset.Daily -> "$minute $hour * * *"
                Preset.Weekdays -> "$minute $hour * * 1-5"
                Preset.Weekly -> "$minute $hour * * $weekday"
                Preset.Custom -> cron.trimSpaces()
            }
        }

    companion object {
        val weekdayLabels = listOf("周日", "周一", "周二", "周三", "周四", "周五", "周六")

        fun daily(time: String) = AutomationSchedule(Preset.Daily, time, 1, "")

        fun weekdays(time: String) = AutomationSchedule(Preset.Weekdays, time, 1, "")

        fun weekly(weekday: Int, time: String) = AutomationSchedule(Preset.Weekly, time, weekday, "")

        /** 已保存的 cron 反推预设；对不上的一律归 custom。 */
        fun parse(schedule: String): AutomationSchedule {
            val cron = schedule.trimSpaces()
            val fallback = AutomationSchedule(Preset.Custom, "09:00", 1, cron)
            if (cron == "0 * * * *") return AutomationSchedule(Preset.Hourly, "09:00", 1, cron)
            val fields = cron.split(' ')
            if (fields.size != 5 || fields[2] != "*" || fields[3] != "*") return fallback
            if (fields[0].length > 2 || fields[1].length > 2) return fallback
            val minute = fields[0].toIntOrNull() ?: return fallback
            val hour = fields[1].toIntOrNull() ?: return fallback
            val time = String.format(Locale.ROOT, "%02d:%02d", hour, minute)
            val day = fields[4]
            return when {
                day == "*" -> AutomationSchedule(Preset.Daily, time, 1, cron)
                day == "1-5" -> AutomationSchedule(Preset.Weekdays, time, 1, cron)
                day.length == 1 && day[0] in '0'..'6' -> AutomationSchedule(Preset.Weekly, time, day[0] - '0', cron)
                else -> fallback
            }
        }

        /** 「每天 09:00」「每周一 09:00」；对不上预设的显示原始 cron。 */
        fun describe(schedule: String): String {
            val parsed = parse(schedule)
            return when (parsed.preset) {
                Preset.Hourly -> Preset.Hourly.label
                Preset.Daily, Preset.Weekdays -> "${parsed.preset.label} ${parsed.time}"
                Preset.Weekly -> "每${weekdayLabels[parsed.weekday]} ${parsed.time}"
                Preset.Custom -> parsed.cron
            }
        }

        /** 下次运行：今天 / 明天 HH:MM，更远显示「M月d日 周X HH:MM」。 */
        fun describeNextRun(millis: Long?, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String {
            if (millis == null || millis <= 0) return "—"
            val target = Instant.ofEpochMilli(millis).atZone(zone)
            val time = format(target.toInstant(), "HH:mm", zone)
            val days = ChronoUnit.DAYS.between(now.atZone(zone).toLocalDate(), target.toLocalDate())
            if (days == 0L) return "今天 $time"
            if (days == 1L) return "明天 $time"
            // java.time：周一 = 1 … 周日 = 7 → cron 口径周日 = 0
            val weekday = weekdayLabels[target.dayOfWeek.value % 7]
            return "${format(target.toInstant(), "M月d日", zone)} $weekday $time"
        }

        fun formatMillis(millis: Long?, zone: ZoneId = ZoneId.systemDefault()): String {
            if (millis == null || millis <= 0) return "—"
            return format(Instant.ofEpochMilli(millis), "yyyy/M/d HH:mm:ss", zone)
        }

        private fun format(instant: Instant, pattern: String, zone: ZoneId): String =
            DateTimeFormatter.ofPattern(pattern, Locale.SIMPLIFIED_CHINESE).format(instant.atZone(zone))

        private fun clamp(raw: String?, low: Int, high: Int, fallback: Int): Int {
            val value = raw?.toIntOrNull() ?: return fallback
            return minOf(high, maxOf(low, value))
        }
    }
}

/** Foundation `.whitespaces` 口径：只去空格 / 制表符（不含换行）。 */
internal fun String.trimSpaces(): String = trim { it == '\t' || Character.isSpaceChar(it) }

/** 编辑草稿 ↔ 定义（桌面 `automationDraft.ts`）。不可变：表单改一项 = `copy` 一份。 */
data class AutomationDraft(
    val engineId: String = "",
    val workspaceName: String = "",
    val cwd: String = "",
    val id: String = "",
    val name: String = "",
    val prompt: String = "",
    val schedule: AutomationSchedule = AutomationSchedule(AutomationSchedule.Preset.Daily, "09:00", 1, "0 9 * * *"),
    val enabled: Boolean = true,
    val graceMinutes: Int = 10,
    val timeoutMinutes: Int = 30,
    val autoApprove: Boolean = true,
    val createdAt: Long = 0,
) {
    constructor(def: AutomationDef, inferredWorkspace: String) : this(
        engineId = def.engineId,
        workspaceName = def.workspaceName ?: inferredWorkspace,
        cwd = def.cwd,
        id = def.id,
        name = def.name,
        prompt = def.prompt,
        schedule = AutomationSchedule.parse(def.schedule),
        enabled = def.enabled,
        graceMinutes = def.graceMinutes,
        timeoutMinutes = def.timeoutMinutes,
        autoApprove = def.autoApprove,
        createdAt = def.createdAt,
    )

    val canSave: Boolean
        get() = name.trimSpaces().isNotEmpty() && prompt.isNotBlank() && cwd.trimSpaces().isNotEmpty() && engineId.isNotEmpty()

    val def: AutomationDef
        get() = AutomationDef(
            id = id, name = name.trimSpaces(), prompt = prompt, cwd = cwd.trimSpaces(),
            workspaceName = workspaceName.ifEmpty { null }, engineId = engineId,
            schedule = schedule.cronExpression, enabled = enabled, graceMinutes = graceMinutes,
            timeoutMinutes = timeoutMinutes, autoApprove = autoApprove, createdAt = createdAt,
        )

    /** 从模板预填名称 / Prompt / 日程。 */
    fun apply(template: AutomationTemplate): AutomationDraft =
        copy(name = template.title, prompt = template.prompt, schedule = template.schedule)
}

/**
 * 模板库（桌面 `automationTemplates.ts` + i18n `automations.templates.*` 的中文文案）。
 * 桌面的模板同样是前端常量，不经后端。
 */
data class AutomationTemplate(
    val id: String,
    val emoji: String,
    val schedule: AutomationSchedule,
    val title: String,
    val description: String,
    val prompt: String,
) {
    companion object {
        val all: List<AutomationTemplate> = listOf(
            AutomationTemplate(
                "standup", "☕️", AutomationSchedule.weekdays("09:00"), "每日站会摘要",
                "工作日早上汇总昨天的提交、未合并的分支和待处理事项。",
                "汇总这个仓库过去 24 小时的 git 提交（作者、要点），列出尚未合并的本地分支和工作区里未提交的改动，最后给出今天最值得先做的 3 件事。输出简洁的 Markdown。",
            ),
            AutomationTemplate(
                "testPatrol", "🧪", AutomationSchedule.daily("08:30"), "测试巡检",
                "每天跑一遍测试，有失败时说明原因和可能的修复。",
                "运行这个项目的测试套件。全部通过就只回复一句通过和用时；有失败时，对每个失败用例给出报错摘要、最可能的原因和建议的修复位置（文件:行）。不要直接修改代码。",
            ),
            AutomationTemplate(
                "dependencyAudit", "🛡️", AutomationSchedule.weekly(1, "10:00"), "依赖安全检查",
                "每周一检查依赖的已知漏洞和过期版本。",
                "检查这个项目的依赖：运行适用的审计命令（如 npm audit、cargo audit、pip-audit），列出有已知漏洞的包、严重程度和可升级到的安全版本，再列出落后超过一个大版本的依赖。不要修改锁文件。",
            ),
            AutomationTemplate(
                "weeklyReport", "📝", AutomationSchedule.weekly(5, "17:30"), "周报草稿",
                "每周五傍晚根据本周提交起草一份周报。",
                "根据这个仓库本周（周一至今）的 git 提交，起草一份周报：按功能/修复/重构分组，每组列要点，最后写下周计划的建议。用中文 Markdown。",
            ),
            AutomationTemplate(
                "todoSweep", "📌", AutomationSchedule.weekly(3, "16:00"), "整理 TODO",
                "每周扫一遍代码里的 TODO / FIXME，按紧急程度排好。",
                "扫描仓库中所有 TODO、FIXME、HACK 注释，按文件归类，标出看起来最紧急或已过期的条目，输出一张表（位置、内容、建议处理方式）。不要修改代码。",
            ),
            AutomationTemplate(
                "branchCleanup", "🌿", AutomationSchedule.weekly(5, "18:00"), "清理分支",
                "每周五列出已合并或长期不动的分支，供你确认删除。",
                "列出这个仓库里已合并到主分支或超过 30 天没有新提交的本地和远程分支，附最后提交时间和作者。只给清单和建议，不要删除任何分支。",
            ),
            AutomationTemplate(
                "docsDrift", "📚", AutomationSchedule.weekly(2, "11:00"), "文档同步检查",
                "每周检查文档与代码是否脱节。",
                "对比 README 和 docs/ 目录里的说明与当前代码，找出已经过时的命令、配置项、文件路径或接口描述，逐条给出位置和建议的修改。不要直接改文件。",
            ),
            AutomationTemplate(
                "logTriage", "🚨", AutomationSchedule.daily("07:30"), "错误日志巡检",
                "每天早上查看最近的错误日志，归类并找出新出现的问题。",
                "查看这个项目最近 24 小时的错误日志（日志位置按项目约定查找），按错误类型归类并计数，标出今天新出现的错误，给出最值得优先处理的一条及原因。",
            ),
        )
    }
}

/** 从 cwd 反推所属工作空间（编辑旧定义时用，桌面 `inferWorkspaceName`）。 */
fun inferAutomationWorkspace(workspaces: List<Workspace>, cwd: String): String {
    if (cwd.isEmpty()) return ""
    return workspaces.firstOrNull { ws -> ws.projects.any { it.path == cwd } }?.name ?: ""
}
