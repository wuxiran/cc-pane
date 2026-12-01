package com.ccpanes.terminal

/**
 * 快照与实时流的拼接：先连 WS 并缓冲，再取快照，按 `endSeq` 去掉已被快照覆盖的部分。
 *
 * 服务端 output 帧带 `endSeq` = 该块最后一个 raw 字节的流内序号（含）。块起点
 * 由 `endSeq - utf8 字节数` 推出。与快照末尾 `snapshotEnd` 比较：
 * - 整块 ≤ snapshotEnd：丢弃（快照已含）
 * - 跨界：裁掉前缀（按 UTF-8 字节，退到字符边界）
 * - 之后：原样写入
 *
 * 不带 `endSeq` 的帧（旧 daemon / emitter 模式）无法判定，快照之前缓冲的一律丢弃
 * （快照在其后读取，必然已含），快照之后的原样写入。
 */
class OutputSequencer {
    var snapshotEnd: Long? = null
        private set
    private val pending = mutableListOf<OutputFrame>()

    data class OutputFrame(val data: String, val endSeq: Long? = null)

    /** 快照到达前：缓冲；之后：返回应写入终端的文本（可能为 null）。 */
    fun accept(frame: OutputFrame): String? {
        val end = snapshotEnd
        if (end == null) {
            pending.add(frame)
            return null
        }
        val out = trim(frame, after = end, buffered = false)
        frame.endSeq?.let { snapshotEnd = maxOf(end, it) }
        return out
    }

    /**
     * 快照就位：返回缓冲帧中需要补写的部分（按到达顺序拼接）。
     * `endSeq == null`（旧版无序号快照）时缓冲帧全部丢弃——快照读取在其后，已含这些输出。
     */
    fun snapshotApplied(endSeq: Long?): String {
        try {
            if (endSeq == null) {
                snapshotEnd = 0
                return ""
            }
            var cursor: Long = endSeq
            val out = StringBuilder()
            for (frame in pending) {
                trim(frame, after = cursor, buffered = true)?.let(out::append)
                frame.endSeq?.let { cursor = maxOf(cursor, it) }
            }
            snapshotEnd = cursor
            return out.toString()
        } finally {
            pending.clear()
        }
    }

    fun reset() {
        snapshotEnd = null
        pending.clear()
    }

    companion object {
        fun trim(frame: OutputFrame, after: Long, buffered: Boolean): String? {
            val end = after
            val frameEnd = frame.endSeq ?: return if (buffered) null else frame.data
            if (frameEnd <= end) return null
            val bytes = frame.data.toByteArray(Charsets.UTF_8)
            val start = if (frameEnd >= bytes.size) frameEnd - bytes.size else 0L
            if (start >= end) return frame.data
            var cut = (end - start).toInt()
            // 退到 UTF-8 字符边界（续字节形如 10xxxxxx）
            while (cut < bytes.size && (bytes[cut].toInt() and 0xC0) == 0x80) cut += 1
            if (cut >= bytes.size) return null
            return String(bytes, cut, bytes.size - cut, Charsets.UTF_8)
        }
    }
}
