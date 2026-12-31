package com.ccpanes.android.tabschedules

import com.ccpanes.core.APIError
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

/** 定时任务的文案，集中放一处便于单测。 */
object TabScheduleText {
    // region 列表

    val menu get() = "定时任务"
    val mark get() = "有定时任务"
    val more get() = "更多操作"
    val done get() = "完成"
    val ok get() = "好"
    val cancel get() = "取消"
    val add get() = "添加定时任务"
    val edit get() = "编辑"
    val pause get() = "暂停"
    val resume get() = "继续"
    val runNow get() = "立即运行"
    val delete get() = "删除"
    val deleteTitle get() = "删除这个定时任务？"
    val failedTitle get() = "操作失败"
    val readOnly get() = "电脑开启了远程只读：可以查看，不能修改。"

    fun empty(target: TabScheduleTarget): String = when {
        target.isChat -> "还没有定时任务。到点会把你写的话发进这个对话。"
        target.isShell -> "还没有定时任务。到点会在这个终端里执行你写的命令。"
        else -> "还没有定时任务。到点会把你写的话发进这个终端。"
    }

    /** 一行状态：标签已关闭 > 已暂停 > 等着执行 > 下次时间。 */
    fun state(schedule: TabSchedule, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String = when {
        schedule.closedAt != null -> "标签已关闭，重新打开后恢复"
        schedule.runRequestedAt != null -> "马上运行"
        !schedule.enabled -> "已暂停"
        schedule.queuedFor != null -> "排队中，空闲后发送"
        else -> parseInstant(schedule.nextRunAt)?.let { "下次 " + time(it, now, zone) } ?: "不会再触发"
    }

    fun lastRun(run: TabScheduleRun, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String {
        val at = parseInstant(run.firedAt ?: run.scheduledFor)?.let { " · " + time(it, now, zone) }.orEmpty()
        val detail = run.detail?.takeIf { it.isNotBlank() }?.let { "：$it" }.orEmpty()
        return "上次 " + runStatus(run.status) + at + detail
    }

    fun runStatus(status: String): String = when (status) {
        "pending" -> "执行中"
        "sent" -> "已发送"
        "queued" -> "排队中"
        "skipped_busy" -> "在忙，已跳过"
        "missed" -> "已错过"
        "failed" -> "失败"
        else -> status
    }

    // endregion

    // region 编辑器

    fun editorTitle(isNew: Boolean) = if (isNew) "新建定时任务" else "编辑定时任务"
    val save get() = "保存"
    val name get() = "名称（可选）"

    fun prompt(target: TabScheduleTarget) = if (target.isShell) "要执行的命令" else "到点发送的话"

    fun promptHint(target: TabScheduleTarget) =
        if (target.isShell) "例如 git fetch --all" else "例如 继续检查 CI"

    val schedule get() = "时间"
    val repeat get() = "重复"

    fun kind(kind: TabScheduleKind) = when (kind) {
        TabScheduleKind.Interval -> "每隔"
        TabScheduleKind.Daily -> "每天"
        TabScheduleKind.Workdays -> "工作日"
        TabScheduleKind.Weekly -> "每周"
        TabScheduleKind.Monthly -> "每月"
        TabScheduleKind.Once -> "只一次"
        TabScheduleKind.Cron -> "自定义（cron）"
    }

    val computerTime get() = "时间按电脑的本地时间。「接下来」和列表里的时刻按手机的时区显示。"
    val every get() = "间隔"
    val unit get() = "单位"
    val minutes get() = "分钟"
    val hours get() = "小时"
    val onlyDays get() = "只在这几天（不选 = 每天）"
    val days get() = "星期"
    val time get() = "时间"
    val addTime get() = "加一个时间"
    val removeTime get() = "删掉这个时间"
    val monthDay get() = "每月几号"

    fun monthDayValue(day: Int) = "$day 日"

    val date get() = "日期"
    val cronHint get() = "分 时 日 月 周"
    val moreOptions get() = "更多选项"
    val window get() = "只在这个时间段内"
    val windowStart get() = "从"
    val windowEnd get() = "到"
    val startDate get() = "开始日期"
    val endDate get() = "结束日期"
    val none get() = "不限"
    val clear get() = "清除"
    val maxRuns get() = "最多运行次数"
    val missed get() = "错过时"
    val overlap get() = "到点时在忙"

    fun missedValue(value: String) = if (value == "skip") "跳过" else "补一次"

    fun overlapValue(value: String) = if (value == "queue") "排队，空闲后发送" else "跳过"

    val previewLoading get() = "正在计算接下来的时间…"
    val previewEmpty get() = "按这个规则不会触发"

    fun preview(next: List<String>, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String =
        "接下来：" + next.mapNotNull(::parseInstant).joinToString("、") { time(it, now, zone) }

    // endregion

    // region 摘要

    private val weekdays = listOf("周日", "周一", "周二", "周三", "周四", "周五", "周六")

    fun weekday(day: Int): String = weekdays.getOrNull(day) ?: "$day"

    /** 日期选择钮上的一个字。 */
    fun weekdayShort(day: Int): String = weekday(day).drop(1)

    private fun daysLabel(days: List<Int>?): String? {
        val set = days.orEmpty().toSortedSet()
        return when {
            set.isEmpty() || set.size == 7 -> null
            set == WORKDAYS -> "工作日"
            set == setOf(0, 6) -> "周末"
            else -> set.joinToString("、", transform = ::weekday)
        }
    }

    private fun timesLabel(times: List<String>?) = cleanTimes(times.orEmpty()).joinToString("、")

    /** 「工作日 每 30 分钟 · 09:00–18:00」；种类不认识时用 [fallback]（电脑给的摘要）。 */
    fun summary(
        rule: TabScheduleRule,
        options: TabScheduleOptions,
        fallback: String = rule.kind,
        zone: ZoneId = ZoneId.systemDefault(),
    ): String {
        val everyDay = "每天"
        val main = when (rule.kind) {
            "interval" -> {
                val n = rule.every ?: 0
                val every = if (rule.unit == "hours") "每 $n 小时" else "每 $n 分钟"
                daysLabel(rule.days)?.let { "$it $every" } ?: every
            }
            "daily" -> "$everyDay ${timesLabel(rule.times)}"
            "weekly" -> "${daysLabel(rule.days) ?: everyDay} ${timesLabel(rule.times)}"
            "monthly" -> "每月 ${rule.day} 日 ${timesLabel(rule.times)}"
            "once" -> {
                val at = rule.at.orEmpty()
                "仅一次 " + (parseOnceAt(at, zone)?.let { localDateTimeText(it).replace('T', ' ') } ?: at)
            }
            "cron" -> "cron ${rule.expr.orEmpty().trim()}"
            else -> return fallback
        }
        return buildList {
            add(main)
            options.window?.let { add("${it.start}–${it.end}") }
            val start = options.startDate
            val end = options.endDate
            when {
                start != null && end != null -> add("$start 至 $end")
                start != null -> add("$start 起")
                end != null -> add("至 $end")
            }
            options.maxRuns?.let { add("最多 $it 次") }
        }.joinToString(" · ")
    }

    fun summary(schedule: TabSchedule, zone: ZoneId = ZoneId.systemDefault()): String =
        summary(schedule.rule, schedule.options, schedule.summary, zone)

    /** 今天 / 明天 HH:mm，更远带日期和星期。 */
    fun time(at: Instant, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String {
        val local = at.atZone(zone)
        val hm = DateTimeFormatter.ofPattern("HH:mm", Locale.ROOT).format(local)
        val date: LocalDate = local.toLocalDate()
        return when (ChronoUnit.DAYS.between(now.atZone(zone).toLocalDate(), date)) {
            0L -> "今天 $hm"
            1L -> "明天 $hm"
            -1L -> "昨天 $hm"
            else -> "${date.monthValue}月${date.dayOfMonth}日 ${weekday(date.dayOfWeek.value % 7)} $hm"
        }
    }

    // endregion

    // region 关闭会话 / 错误

    /**
     * 关闭 [target] 的确认框里追加的一段：逐条列出还会触发的定时（[active]）；没有就是 null。
     * 定时跟着标签走（docs/127 §1）：对话 / 没分屏的标签关掉就停；分屏只关一格不停；不知道标签的两种都可能。
     */
    fun endWarning(target: TabScheduleTarget, active: List<TabSchedule>, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String? {
        if (active.isEmpty()) return null
        val n = active.size
        return buildString {
            append(
                when {
                    target.paneId != null -> "这个标签有 $n 个定时任务。只关这一格，它们会继续，整个标签关掉才停："
                    target.tabId != null -> "这里有 $n 个定时任务，关闭后会停下："
                    else -> "这里有 $n 个定时任务，如果标签也随之关闭，它们会停下："
                },
            )
            for (schedule in active) {
                append("\n• ").append(schedule.title).append("（").append(summary(schedule, zone))
                append("，").append(state(schedule, now, zone)).append("）")
            }
            if (target.paneId == null) {
                append("\n在电脑上重新打开这个标签后会恢复。")
            } else if (active.any { it.paneId == target.paneId }) {
                append("\n其中指定发到这一格的，这一格关掉后到点会失败。")
            }
        }
    }

    fun describe(error: Throwable): String {
        if (error is APIError.Network) return "连不上电脑：${error.detail}"
        if (error !is TabScheduleError) return error.message ?: error.toString()
        if (error.isUnsupported) return "电脑端 CC-Panes 版本较旧，不支持标签定时任务"
        return when (error.code) {
            "READ_ONLY" -> "电脑开启了远程只读，不能修改定时任务。可在桌面端开启「允许已登录的远程会话写入」。"
            "TAB_SCHEDULE_INVALID", "WORKBENCH_SCHEDULE_INVALID" -> "设置有问题：" + error.message
            "TAB_SCHEDULE_NEVER_FIRES" -> "按这个规则不会再触发，请先改时间。"
            "TAB_SCHEDULE_LIMIT" -> "这个标签的定时任务已经到上限，先删掉几条。"
            TabScheduleError.NOT_FOUND -> "这个定时任务已经不在了。"
            TabScheduleError.TAB_NOT_FOUND -> "电脑上找不到这个会话的标签，暂时不能加定时任务。"
            else -> error.message.orEmpty()
        }
    }

    // endregion
}
