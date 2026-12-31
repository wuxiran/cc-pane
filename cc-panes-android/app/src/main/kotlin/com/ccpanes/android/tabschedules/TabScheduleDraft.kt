package com.ccpanes.android.tabschedules

import com.ccpanes.core.parseISO8601
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit

/** 编辑器里的规则种类：「工作日」是「每周」选周一到周五的快捷方式（同桌面 `scheduleRules.ts`）。 */
enum class TabScheduleKind { Interval, Daily, Workdays, Weekly, Monthly, Once, Cron }

internal val WORKDAYS = setOf(1, 2, 3, 4, 5)

/** 编辑草稿 ↔ 规则。不可变：表单改一项 = `copy` 一份；数字框存原文，免得边输边被改写。 */
data class TabScheduleDraft(
    /** null = 新建。 */
    val id: String? = null,
    val name: String = "",
    val prompt: String = "",
    val kind: TabScheduleKind = TabScheduleKind.Interval,
    val every: String = "30",
    val unit: String = "minutes",
    /** 「每隔」只在这几天（空 = 每天）。 */
    val intervalDays: Set<Int> = emptySet(),
    val times: List<String> = listOf("09:00"),
    val days: Set<Int> = setOf(1),
    val monthDay: Int = 1,
    /** 原样保存服务端给的写法：带时区的时刻没被改过就不重写。 */
    val onceAt: String = "",
    val cron: String = "*/30 9-18 * * 1-5",
    val windowOn: Boolean = false,
    val windowStart: String = "09:00",
    val windowEnd: String = "18:00",
    val startDate: String = "",
    val endDate: String = "",
    /** 空 = 不限。 */
    val maxRuns: String = "",
    val missed: String = "catch_up",
    val overlap: String = "skip",
) {
    val usesTimes: Boolean
        get() = kind in setOf(TabScheduleKind.Daily, TabScheduleKind.Workdays, TabScheduleKind.Weekly, TabScheduleKind.Monthly)

    /** 「更多」里有没有改过的项（有就默认展开）。 */
    val hasExtraOptions: Boolean
        get() = windowOn || startDate.isNotEmpty() || endDate.isNotEmpty() || maxRuns.isNotEmpty() ||
            missed != "catch_up" || overlap != "skip"

    /** 规则能不能拿去预览（细节由电脑校验）。 */
    val isRuleComplete: Boolean
        get() = when (kind) {
            TabScheduleKind.Interval -> (every.toIntOrNull() ?: 0) > 0
            TabScheduleKind.Daily, TabScheduleKind.Workdays, TabScheduleKind.Monthly -> times.isNotEmpty()
            TabScheduleKind.Weekly -> times.isNotEmpty() && days.isNotEmpty()
            TabScheduleKind.Once -> onceAt.isNotEmpty()
            TabScheduleKind.Cron -> cron.isNotBlank()
        } && (kind == TabScheduleKind.Once || maxRuns.isEmpty() || (maxRuns.toIntOrNull() ?: 0) > 0)

    val canSave: Boolean get() = prompt.isNotBlank() && isRuleComplete

    val rule: TabScheduleRule
        get() = when (kind) {
            TabScheduleKind.Interval ->
                TabScheduleRule("interval", every = every.toIntOrNull() ?: 0, unit = unit, days = intervalDays.sorted())
            TabScheduleKind.Daily -> TabScheduleRule("daily", times = cleanTimes(times))
            TabScheduleKind.Workdays -> TabScheduleRule("weekly", days = WORKDAYS.sorted(), times = cleanTimes(times))
            TabScheduleKind.Weekly -> TabScheduleRule("weekly", days = days.sorted(), times = cleanTimes(times))
            TabScheduleKind.Monthly -> TabScheduleRule("monthly", day = monthDay, times = cleanTimes(times))
            TabScheduleKind.Once -> TabScheduleRule("once", at = onceAt)
            TabScheduleKind.Cron -> TabScheduleRule("cron", expr = cron.trim())
        }

    /** 一次性没有「时间段 / 起止日期 / 次数」可言，只留错过与在忙的处理。 */
    val options: TabScheduleOptions
        get() = if (kind == TabScheduleKind.Once) {
            TabScheduleOptions(missed = missed, overlap = overlap)
        } else {
            TabScheduleOptions(
                window = if (windowOn) TabScheduleWindow(windowStart, windowEnd) else null,
                startDate = startDate.ifEmpty { null },
                endDate = endDate.ifEmpty { null },
                maxRuns = maxRuns.toIntOrNull(),
                missed = missed,
                overlap = overlap,
            )
        }

    /** 新建时带上目标标签；修改时 [target] 传 null（契约：修改不改目标）。 */
    fun request(target: TabScheduleTarget?): SetTabScheduleRequest = SetTabScheduleRequest(
        tabId = target?.tabId,
        sessionId = target?.sessionId,
        tabTitle = target?.title?.ifEmpty { null },
        tabKind = target?.kind,
        paneId = target?.paneId,
        projectPath = target?.projectPath,
        cliTool = target?.cliTool,
        name = name.trim().ifEmpty { null },
        prompt = prompt.trim(),
        rule = rule,
        options = options,
    )

    companion object {
        /** 新建：一次性默认明早 9 点。 */
        fun new(today: LocalDate = LocalDate.now()): TabScheduleDraft =
            TabScheduleDraft(onceAt = localDateTimeText(today.plusDays(1).atTime(9, 0)))

        /** 已存的定时 → 草稿；认不出的规则种类返回 null（不给编辑，免得存坏）。 */
        fun of(schedule: TabSchedule, today: LocalDate = LocalDate.now()): TabScheduleDraft? {
            val rule = schedule.rule
            val options = schedule.options
            val base = new(today).copy(
                id = schedule.id,
                name = schedule.name.orEmpty(),
                prompt = schedule.prompt,
                windowOn = options.window != null,
                windowStart = options.window?.start ?: "09:00",
                windowEnd = options.window?.end ?: "18:00",
                startDate = options.startDate.orEmpty(),
                endDate = options.endDate.orEmpty(),
                maxRuns = options.maxRuns?.toString().orEmpty(),
                missed = options.missed,
                overlap = options.overlap,
            )
            val times = rule.times.orEmpty()
            val days = rule.days.orEmpty().toSet()
            return when (rule.kind) {
                "interval" -> base.copy(
                    kind = TabScheduleKind.Interval, every = (rule.every ?: 30).toString(), unit = rule.unit ?: "minutes", intervalDays = days,
                )
                "daily" -> base.copy(kind = TabScheduleKind.Daily, times = times)
                "weekly" -> base.copy(
                    kind = if (days == WORKDAYS) TabScheduleKind.Workdays else TabScheduleKind.Weekly, days = days, times = times,
                )
                "monthly" -> base.copy(kind = TabScheduleKind.Monthly, monthDay = rule.day ?: 1, times = times)
                "once" -> base.copy(kind = TabScheduleKind.Once, onceAt = rule.at.orEmpty())
                "cron" -> base.copy(kind = TabScheduleKind.Cron, cron = rule.expr.orEmpty())
                else -> null
            }
        }
    }
}

internal fun cleanTimes(times: List<String>): List<String> = times.map { it.trim() }.filter { it.isNotEmpty() }.distinct().sorted()

private val localDateTime = DateTimeFormatter.ofPattern("yyyy-MM-dd'T'HH:mm")

internal fun localDateTimeText(value: LocalDateTime): String = localDateTime.format(value)

/** `at` 的两种写法 → 用来显示 / 选时间的日期时间：带时区的时刻换算到手机时区，不带的原样。 */
internal fun parseOnceAt(at: String, zone: ZoneId = ZoneId.systemDefault()): LocalDateTime? =
    parseISO8601(at)?.atZone(zone)?.toLocalDateTime()?.truncatedTo(ChronoUnit.MINUTES)
        ?: runCatching { LocalDateTime.parse(at.replace(' ', 'T')) }.getOrNull()

internal fun parseDateText(value: String): LocalDate? = runCatching { LocalDate.parse(value) }.getOrNull()

internal fun parseTimeText(value: String): LocalTime? = runCatching { LocalTime.parse(value) }.getOrNull()

internal fun parseInstant(value: String?): Instant? = value?.let(::parseISO8601)
