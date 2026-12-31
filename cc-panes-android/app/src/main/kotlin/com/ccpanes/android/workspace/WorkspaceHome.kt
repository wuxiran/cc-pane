package com.ccpanes.android.workspace

import com.ccpanes.android.mirror.cliDisplayName
import com.ccpanes.core.CliTool
import com.ccpanes.core.LastPrompt
import com.ccpanes.core.LaunchRecord
import com.ccpanes.core.LocalizedStandardOrder
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.SessionIndexEntry
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.Workspace
import com.ccpanes.core.WorkspaceProject
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.nonEmpty
import com.ccpanes.core.normalizeProjectPath
import com.ccpanes.core.parseLooseISO8601
import com.ccpanes.core.pathBasename
import com.ccpanes.core.readableSessionLine
import com.ccpanes.core.shortRelative
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.ChronoUnit

/** 工作区首页 / 工作空间内 / 全部历史里的一条会话：会话索引条目 + 它此刻是否还活着。 */
data class SessionRow(
    val computerId: String,
    val entry: SessionIndexEntry,
    val title: String,
    /** 仍在跑的会话卡（终端 tab 里同一张）；已结束为 null。 */
    val live: MirrorCard? = null,
) {
    val id: String get() = computerId + "|" + entry.sessionId
    val time: Long get() = entry.mtimeMs
    val phase: SessionPhase? get() = live?.phase

    /** 第二行：最近进展；没有进展摘要、标题又不是取自首条输入时退到首条输入。 */
    val summary: String
        get() {
            val last = readableSessionLine(entry.lastSummary)
            if (last.isNotEmpty()) return last
            val first = readableSessionLine(entry.firstPrompt)
            return if (first == title) "" else first
        }

    /** 副标题：还在跑的会话优先显示你最后说的话。 */
    val subtitle: String get() = LastPrompt.line(live?.info?.lastPrompt, title) ?: summary

    /** 能直接续接的 CLI（启动接口只认 claude / codex）。 */
    val resumableTool: CliTool? get() = CliTool.of(entry.cliTool)?.takeIf { it != CliTool.None }

    /** 所在位置：工作空间名，项目名不同再补上。 */
    val place: String
        get() {
            val workspace = nonEmpty(entry.workspaceName).orEmpty()
            val project = nonEmpty(entry.projectName) ?: pathBasename(entry.cwd)
            if (workspace.isEmpty()) return project
            return if (project.isEmpty() || project == workspace) workspace else "$workspace / $project"
        }
}

enum class WorkspaceSort(val rawValue: String, val label: String) {
    Recent("recent", "最近使用"),
    Name("name", "名称"),
    ;

    companion object {
        fun of(raw: String?): WorkspaceSort = entries.firstOrNull { it.rawValue == raw } ?: Recent
    }
}

/** 工作区改版的纯逻辑：会话行、归属、排序、筛选、按天分组。视图只负责摆放。 */
object WorkspaceHome {
    /**
     * 会话索引 → 会话行（按最后活动时间倒序）。读不出标题的不列。
     * 活会话靠启动历史对上：索引的 sessionId 是 CLI 的 resume id，启动历史记着它对应的 PTY 会话。
     */
    fun rows(computerId: String, index: List<SessionIndexEntry>, history: List<LaunchRecord>, cards: List<MirrorCard>): List<SessionRow> {
        val ptyByResume = HashMap<String, String>()
        for (record in history) {
            val resume = nonEmpty(record.resumeSessionId) ?: continue
            val pty = nonEmpty(record.ptySessionId) ?: continue
            ptyByResume.putIfAbsent(resume, pty)
        }
        val live = HashMap<String, MirrorCard>()
        for (card in cards) if (card.phase != SessionPhase.Exited) live.putIfAbsent(card.sessionId, card)
        val seen = HashSet<String>()
        val rows = ArrayList<SessionRow>()
        for (entry in index) {
            if (!seen.add(entry.sessionId)) continue
            val title = entry.displayTitle
            if (title.isEmpty()) continue
            rows += SessionRow(computerId, entry, title, ptyByResume[entry.sessionId]?.let { live[it] })
        }
        // sortedByDescending 是稳定排序：同一时间保持索引原顺序
        return rows.sortedByDescending { it.time }
    }

    /** path 是否就是 root 或在 root 之下（按规范化路径比，避免 /a/bc 被当成 /a/b 的子目录）。 */
    fun isInside(path: String, root: String): Boolean {
        val p = normalizeProjectPath(path)
        val r = normalizeProjectPath(root)
        if (p.isEmpty() || r.isEmpty()) return false
        return p == r || p.startsWith(if (r.endsWith("/")) r else "$r/")
    }

    fun belongs(row: SessionRow, project: WorkspaceProject): Boolean = isInside(row.entry.cwd, project.path)

    /** 会话属于某工作空间：cwd 在工作空间路径或它的项目之下；都对不上时才看索引记的工作空间名。 */
    fun belongs(row: SessionRow, workspace: Workspace): Boolean {
        workspace.trimmedPath?.let { if (isInside(row.entry.cwd, it)) return true }
        if (workspace.projects.any { belongs(row, it) }) return true
        return nonEmpty(row.entry.workspaceName) == workspace.name
    }

    /** 每个工作空间最后一次被用到的时间（毫秒）：它的会话的最后活动与启动记录取较晚者；没用过的不在表里。 */
    fun lastUsed(workspaces: List<Workspace>, rows: List<SessionRow>, history: List<LaunchRecord>): Map<String, Long> {
        val out = HashMap<String, Long>()
        for (workspace in workspaces) {
            var latest = rows.firstOrNull { belongs(it, workspace) }?.time ?: 0L
            for (record in history) {
                val named = nonEmpty(record.workspaceName) == workspace.name
                val inProject = record.projectPath?.let { path -> workspace.projects.any { isInside(path, it.path) } } ?: false
                if (!(named || inProject)) continue
                val date = record.launchedAt?.let(::parseLooseISO8601) ?: continue
                latest = maxOf(latest, date.toEpochMilli())
                break // 启动历史本身按时间倒序，第一条命中的就是最新的
            }
            if (latest > 0) out[workspace.id] = latest
        }
        return out
    }

    /** 置顶永远在前；「最近使用」按最后使用时间倒序（没用过的按名称排在后面），「名称」按显示名。 */
    fun ordered(workspaces: List<Workspace>, lastUsed: Map<String, Long>, sort: WorkspaceSort): List<Workspace> {
        var comparator = compareByDescending<Workspace> { it.isPinned }
        if (sort == WorkspaceSort.Recent) comparator = comparator.thenByDescending { lastUsed[it.id] ?: 0L }
        return workspaces.sortedWith(comparator.thenBy(LocalizedStandardOrder) { it.displayName })
    }

    fun normalizedQuery(text: String): String = text.trim().lowercase()

    private fun contains(haystack: String?, query: String): Boolean = haystack.orEmpty().lowercase().contains(query)

    /** query 已经过 [normalizedQuery]；空串匹配一切。 */
    fun matches(row: SessionRow, query: String): Boolean =
        query.isEmpty() || contains(row.title, query) || contains(row.entry.lastSummary, query) ||
            contains(row.entry.firstPrompt, query) || contains(row.live?.info?.lastPrompt, query) || contains(row.place, query)

    fun matches(project: WorkspaceProject, query: String): Boolean =
        query.isEmpty() || contains(project.displayName, query) || contains(project.path, query)

    /** 工作空间名命中，或它的任一项目命中。 */
    fun matches(workspace: Workspace, query: String): Boolean =
        query.isEmpty() || contains(workspace.displayName, query) || contains(workspace.name, query) ||
            workspace.projects.any { matches(it, query) }

    data class DayGroup(val label: String, val rows: List<SessionRow>)

    /** 按天分组（输入已按时间倒序）：今天 / 昨天 / 更早的给「M月d日」，跨年带年份。 */
    fun dayGroups(rows: List<SessionRow>, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): List<DayGroup> {
        val groups = ArrayList<DayGroup>()
        for (row in rows) {
            val label = dayLabel(Instant.ofEpochMilli(row.time), now, zone)
            val last = groups.lastOrNull()
            if (last?.label == label) groups[groups.lastIndex] = last.copy(rows = last.rows + row) else groups += DayGroup(label, listOf(row))
        }
        return groups
    }

    fun dayLabel(date: Instant, now: Instant, zone: ZoneId): String {
        val day = LocalDate.ofInstant(date, zone)
        val today = LocalDate.ofInstant(now, zone)
        val days = ChronoUnit.DAYS.between(day, today)
        if (days <= 0) return "今天"
        if (days == 1L) return "昨天"
        val monthDay = "${day.monthValue}月${day.dayOfMonth}日"
        return if (day.year == today.year) monthDay else "${day.year}年$monthDay"
    }

    /** 元信息行：位置 · CLI · 相对时间。 */
    fun meta(row: SessionRow, showPlace: Boolean = true, now: Instant = Instant.now()): String {
        val ago = if (row.time > 0) shortRelative(dateFromMillis(row.time), now) else null
        return listOf(if (showPlace) row.place else "", cliDisplayName(row.entry.cliTool), ago.orEmpty())
            .filter { it.isNotEmpty() }.joinToString(" · ")
    }

    /** 工作空间行右侧的活会话汇总：最要紧的那一类（等你 > 在跑 > 空闲）及其个数。 */
    fun liveSummary(phases: List<SessionPhase>): String {
        val waiting = phases.count { it == SessionPhase.Waiting }
        if (waiting > 0) return "$waiting 等你"
        val running = phases.count { it == SessionPhase.Running }
        if (running > 0) return "$running 在跑"
        val idle = phases.count { it == SessionPhase.Idle }
        return if (idle > 0) "$idle 空闲" else ""
    }

    /** 状态词：活会话用相位，已结束的看能不能续接。 */
    fun statusText(row: SessionRow): String = when (row.phase) {
        SessionPhase.Waiting -> "等你回复"
        SessionPhase.Running -> "运行中"
        SessionPhase.Idle -> "空闲"
        else -> if (row.resumableTool == null) "已结束" else "可续接"
    }
}
