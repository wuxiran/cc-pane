package com.ccpanes.android.tabschedules

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import com.ccpanes.core.APIError
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

/** 定时任务的文案（中 / 英），与其他页面一样写在代码里；系统语言是中文用中文，否则用英文。 */
class TabScheduleText(private val zh: Boolean) {
    private fun s(zh: String, en: String): String = if (this.zh) zh else en

    // region 列表

    val menu get() = s("定时任务", "Scheduled tasks")
    val mark get() = s("有定时任务", "Has scheduled tasks")
    val more get() = s("更多操作", "More actions")
    val done get() = s("完成", "Done")
    val ok get() = s("好", "OK")
    val cancel get() = s("取消", "Cancel")
    val add get() = s("添加定时任务", "Add scheduled task")
    val edit get() = s("编辑", "Edit")
    val pause get() = s("暂停", "Pause")
    val resume get() = s("继续", "Resume")
    val runNow get() = s("立即运行", "Run now")
    val delete get() = s("删除", "Delete")
    val deleteTitle get() = s("删除这个定时任务？", "Delete this scheduled task?")
    val failedTitle get() = s("操作失败", "Couldn't do that")
    val readOnly get() = s("电脑开启了远程只读：可以查看，不能修改。", "This computer is read-only for remote devices: you can view but not change tasks.")

    fun empty(target: TabScheduleTarget): String = when {
        target.isChat -> s("还没有定时任务。到点会把你写的话发进这个对话。", "No scheduled tasks yet. When one is due, your message is sent to this chat.")
        target.isShell -> s("还没有定时任务。到点会在这个终端里执行你写的命令。", "No scheduled tasks yet. When one is due, your command runs in this terminal.")
        else -> s("还没有定时任务。到点会把你写的话发进这个终端。", "No scheduled tasks yet. When one is due, your message is sent to this terminal.")
    }

    val chatNotOpen
        get() = s(
            "这个对话没有在电脑的标签里打开。到点时电脑上要开着它，否则那一次会失败。",
            "This chat isn't open in a tab on the computer. It must be open there when a task is due, or that run fails.",
        )

    /** 一行状态：标签已关闭 > 已暂停 > 等着执行 > 下次时间。 */
    fun state(schedule: TabSchedule, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String = when {
        schedule.closedAt != null -> s("标签已关闭，重新打开后恢复", "Tab closed; resumes when reopened")
        schedule.runRequestedAt != null -> s("马上运行", "Running shortly")
        !schedule.enabled -> s("已暂停", "Paused")
        schedule.queuedFor != null -> s("排队中，空闲后发送", "Queued until idle")
        else -> parseInstant(schedule.nextRunAt)?.let { s("下次 ", "Next: ") + time(it, now, zone) } ?: s("不会再触发", "Won't run again")
    }

    fun lastRun(run: TabScheduleRun, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String {
        val at = parseInstant(run.firedAt ?: run.scheduledFor)?.let { " · " + time(it, now, zone) }.orEmpty()
        val detail = run.detail?.takeIf { it.isNotBlank() }?.let { s("：", ": ") + it }.orEmpty()
        return s("上次 ", "Last: ") + runStatus(run.status) + at + detail
    }

    fun runStatus(status: String): String = when (status) {
        "pending" -> s("执行中", "running")
        "sent" -> s("已发送", "sent")
        "queued" -> s("排队中", "queued")
        "skipped_busy" -> s("在忙，已跳过", "busy, skipped")
        "missed" -> s("已错过", "missed")
        "failed" -> s("失败", "failed")
        else -> status
    }

    // endregion

    // region 编辑器

    fun editorTitle(isNew: Boolean) = if (isNew) s("新建定时任务", "New scheduled task") else s("编辑定时任务", "Edit scheduled task")
    val save get() = s("保存", "Save")
    val name get() = s("名称（可选）", "Name (optional)")

    fun prompt(target: TabScheduleTarget) = if (target.isShell) s("要执行的命令", "Command to run") else s("到点发送的话", "Message to send")

    fun promptHint(target: TabScheduleTarget) =
        if (target.isShell) s("例如 git fetch --all", "e.g. git fetch --all") else s("例如 继续检查 CI", "e.g. Check CI again")

    val schedule get() = s("时间", "Schedule")
    val repeat get() = s("重复", "Repeat")

    fun kind(kind: TabScheduleKind) = when (kind) {
        TabScheduleKind.Interval -> s("每隔", "Every…")
        TabScheduleKind.Daily -> s("每天", "Daily")
        TabScheduleKind.Workdays -> s("工作日", "Weekdays")
        TabScheduleKind.Weekly -> s("每周", "Weekly")
        TabScheduleKind.Monthly -> s("每月", "Monthly")
        TabScheduleKind.Once -> s("只一次", "Once")
        TabScheduleKind.Cron -> s("自定义（cron）", "Custom (cron)")
    }

    val computerTime
        get() = s(
            "时间按电脑的本地时间。「接下来」和列表里的时刻按手机的时区显示。",
            "Times use the computer's local time. Upcoming runs are shown in this phone's time zone.",
        )
    val every get() = s("间隔", "Interval")
    val unit get() = s("单位", "Unit")
    val minutes get() = s("分钟", "minutes")
    val hours get() = s("小时", "hours")
    val onlyDays get() = s("只在这几天（不选 = 每天）", "Only on these days (none = every day)")
    val days get() = s("星期", "Days")
    val time get() = s("时间", "Time")
    val addTime get() = s("加一个时间", "Add a time")
    val removeTime get() = s("删掉这个时间", "Remove this time")
    val monthDay get() = s("每月几号", "Day of month")

    fun monthDayValue(day: Int) = s("$day 日", "$day")

    val date get() = s("日期", "Date")
    val cronHint get() = s("分 时 日 月 周", "min hour day month weekday")
    val moreOptions get() = s("更多选项", "More options")
    val window get() = s("只在这个时间段内", "Only within a time window")
    val windowStart get() = s("从", "From")
    val windowEnd get() = s("到", "To")
    val startDate get() = s("开始日期", "Start date")
    val endDate get() = s("结束日期", "End date")
    val none get() = s("不限", "None")
    val clear get() = s("清除", "Clear")
    val maxRuns get() = s("最多运行次数", "Max runs")
    val missed get() = s("错过时", "If missed")
    val overlap get() = s("到点时在忙", "If busy when due")

    fun missedValue(value: String) = if (value == "skip") s("跳过", "Skip") else s("补一次", "Run once later")

    fun overlapValue(value: String) = if (value == "queue") s("排队，空闲后发送", "Queue until idle") else s("跳过", "Skip")

    val previewLoading get() = s("正在计算接下来的时间…", "Working out upcoming runs…")
    val previewEmpty get() = s("按这个规则不会触发", "This rule never runs")

    fun preview(next: List<String>, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String =
        s("接下来：", "Upcoming: ") + next.mapNotNull(::parseInstant).joinToString(s("、", ", ")) { time(it, now, zone) }

    // endregion

    // region 摘要

    private val zhWeekdays = listOf("周日", "周一", "周二", "周三", "周四", "周五", "周六")
    private val enWeekdays = listOf("Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat")

    fun weekday(day: Int): String = (if (zh) zhWeekdays else enWeekdays).getOrNull(day) ?: "$day"

    /** 日期选择钮上的一个字。 */
    fun weekdayShort(day: Int): String = if (zh) weekday(day).drop(1) else weekday(day).take(2)

    private fun daysLabel(days: List<Int>?): String? {
        val set = days.orEmpty().toSortedSet()
        return when {
            set.isEmpty() || set.size == 7 -> null
            set == WORKDAYS -> s("工作日", "Weekdays")
            set == setOf(0, 6) -> s("周末", "Weekends")
            else -> set.joinToString(s("、", ", "), transform = ::weekday)
        }
    }

    private fun timesLabel(times: List<String>?) = cleanTimes(times.orEmpty()).joinToString(s("、", ", "))

    /** 「工作日 每 30 分钟 · 09:00–18:00」；种类不认识时用 [fallback]（电脑给的摘要）。 */
    fun summary(
        rule: TabScheduleRule,
        options: TabScheduleOptions,
        fallback: String = rule.kind,
        zone: ZoneId = ZoneId.systemDefault(),
    ): String {
        val everyDay = s("每天", "Daily")
        val main = when (rule.kind) {
            "interval" -> {
                val n = rule.every ?: 0
                val every = if (rule.unit == "hours") s("每 $n 小时", "every $n h") else s("每 $n 分钟", "every $n min")
                daysLabel(rule.days)?.let { "$it $every" } ?: every.replaceFirstChar { it.uppercase() }
            }
            "daily" -> "$everyDay ${timesLabel(rule.times)}"
            "weekly" -> "${daysLabel(rule.days) ?: everyDay} ${timesLabel(rule.times)}"
            "monthly" -> s("每月 ${rule.day} 日", "Monthly on day ${rule.day}") + " " + timesLabel(rule.times)
            "once" -> {
                val at = rule.at.orEmpty()
                s("仅一次 ", "Once at ") + (parseOnceAt(at, zone)?.let { localDateTimeText(it).replace('T', ' ') } ?: at)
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
                start != null && end != null -> add(s("$start 至 $end", "$start to $end"))
                start != null -> add(s("$start 起", "from $start"))
                end != null -> add(s("至 $end", "until $end"))
            }
            options.maxRuns?.let { add(s("最多 $it 次", "at most $it runs")) }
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
            0L -> s("今天 $hm", "today $hm")
            1L -> s("明天 $hm", "tomorrow $hm")
            -1L -> s("昨天 $hm", "yesterday $hm")
            else -> {
                val day = if (zh) "${date.monthValue}月${date.dayOfMonth}日" else DateTimeFormatter.ofPattern("MMM d", Locale.ENGLISH).format(date)
                "$day ${weekday(date.dayOfWeek.value % 7)} $hm"
            }
        }
    }

    // endregion

    // region 关闭会话 / 错误

    /** 关闭会话、结束对话的确认框里追加的一段：逐条列出会停下的定时；没有就是 null。 */
    fun endWarning(active: List<TabSchedule>, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String? {
        if (active.isEmpty()) return null
        val n = active.size
        return buildString {
            append(s("这里有 $n 个定时任务，关闭后会停下：", if (n == 1) "1 scheduled task here will stop:" else "$n scheduled tasks here will stop:"))
            for (schedule in active) {
                append("\n• ").append(schedule.title).append(s("（", " (")).append(summary(schedule, zone))
                append(s("，", ", ")).append(state(schedule, now, zone)).append(s("）", ")"))
            }
            append("\n").append(s("在电脑上重新打开这个标签后会恢复。", "They resume if the tab is reopened on the computer."))
        }
    }

    fun describe(error: Throwable): String {
        if (error is APIError.Network) return s("连不上电脑：${error.detail}", "Can't reach the computer: ${error.detail}")
        if (error !is TabScheduleError) return error.message ?: error.toString()
        if (error.isUnsupported) return s("电脑端 CC-Panes 版本较旧，不支持标签定时任务", "CC-Panes on this computer is too old for scheduled tasks")
        return when (error.code) {
            "READ_ONLY" -> s(
                "电脑开启了远程只读，不能修改定时任务。可在桌面端开启「允许已登录的远程会话写入」。",
                "This computer is read-only for remote devices. Allow signed-in remote sessions to write in the desktop settings.",
            )
            "TAB_SCHEDULE_INVALID", "WORKBENCH_SCHEDULE_INVALID" -> s("设置有问题：", "Invalid settings: ") + error.message
            "TAB_SCHEDULE_NEVER_FIRES" -> s("按这个规则不会再触发，请先改时间。", "This rule won't run again. Change the schedule first.")
            "TAB_SCHEDULE_LIMIT" -> s("这个标签的定时任务已经到上限，先删掉几条。", "This tab has reached its limit of scheduled tasks. Delete some first.")
            TabScheduleError.NOT_FOUND -> s("这个定时任务已经不在了。", "This scheduled task no longer exists.")
            TabScheduleError.TAB_NOT_FOUND -> s("电脑上找不到这个会话的标签，暂时不能加定时任务。", "The computer has no tab for this session, so a task can't be added.")
            else -> error.message.orEmpty()
        }
    }

    // endregion

    companion object {
        fun of(locale: Locale?): TabScheduleText = TabScheduleText(zh = locale == null || locale.language == "zh")
    }
}

@Composable
fun rememberTabScheduleText(): TabScheduleText {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { TabScheduleText.of(locale) }
}
