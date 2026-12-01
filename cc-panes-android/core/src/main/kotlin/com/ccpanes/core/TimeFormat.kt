package com.ccpanes.core

import java.text.Collator
import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** ISO8601（带/不带小数秒，`Z` 或时区偏移）。 */
fun parseISO8601(text: String): Instant? =
    runCatching { OffsetDateTime.parse(text).toInstant() }.getOrNull()

/**
 * 兼容微秒精度 / 带时区偏移的 ISO8601（launch-history 的 `2026-11-27T09:59:00.649625+00:00`）。
 * java.time 本身就接受 1~9 位小数秒，这里保留与 iOS 同名的入口。
 */
fun parseLooseISO8601(text: String): Instant? = parseISO8601(text.trim())

fun dateFromMillis(ms: Long?): Instant? = ms?.let(Instant::ofEpochMilli)

/** 「3 分钟前」式短相对时间（列表元信息用）。 */
fun shortRelative(date: Instant?, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String? {
    date ?: return null
    val seconds = maxOf(0L, now.epochSecond - date.epochSecond)
    return when {
        seconds < 60 -> "刚刚"
        seconds < 3600 -> "${seconds / 60} 分钟前"
        seconds < 86_400 -> "${seconds / 3600} 小时前"
        seconds < 86_400L * 30 -> "${seconds / 86_400} 天前"
        else -> DateTimeFormatter.ofPattern("M月d日").format(date.atZone(zone))
    }
}

/** 路径缩写：/Users/x/… → ~/…（仅展示）。 */
fun abbreviatePath(path: String): String {
    val parts = path.split('/').filter { it.isNotEmpty() }
    if ((path.startsWith("/Users/") || path.startsWith("/home/")) && parts.size >= 2) {
        return "~/" + parts.drop(2).joinToString("/")
    }
    return path
}

private val collator = ThreadLocal.withInitial {
    Collator.getInstance().apply { strength = Collator.SECONDARY }
}

/**
 * 对应 Foundation 的 `localizedStandardCompare`（访达式排序）：不分大小写、按区域排序，
 * 连续数字按数值比较（`布局 2` < `布局 10`）。
 */
fun localizedStandardCompare(a: String, b: String): Int {
    val collate = checkNotNull(collator.get())
    var i = 0
    var j = 0
    while (i < a.length && j < b.length) {
        val digits = a[i].isDigit() && b[j].isDigit()
        val endA = runEnd(a, i, digits)
        val endB = runEnd(b, j, digits)
        val result = if (digits) {
            val x = a.substring(i, endA).trimStart('0')
            val y = b.substring(j, endB).trimStart('0')
            if (x.length != y.length) x.length.compareTo(y.length) else x.compareTo(y)
        } else {
            collate.compare(a.substring(i, endA), b.substring(j, endB))
        }
        if (result != 0) return result
        i = endA
        j = endB
    }
    return (a.length - i).compareTo(b.length - j)
}

/** 从 [start] 起同类（数字 / 非数字）字符段的结束下标；非数字段在遇到数字时结束。 */
private fun runEnd(text: String, start: Int, digits: Boolean): Int {
    var end = start
    if (digits) {
        while (end < text.length && text[end].isDigit()) end++
    } else {
        end++ // 至少前进一个字符（另一侧此处可能是数字）
        while (end < text.length && !text[end].isDigit()) end++
    }
    return end
}

/** 按 [localizedStandardCompare] 排序的比较器。 */
val LocalizedStandardOrder: Comparator<String> = Comparator(::localizedStandardCompare)
