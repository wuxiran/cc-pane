package com.ccpanes.core

/**
 * 日志出口。纯逻辑不依赖 `android.util.Log`（JVM 单测里不可用）：默认丢弃，
 * App 启动时装上 `platform.installAndroidLog()`。错误一律先过 [LogRedaction.describe]。
 */
object CoreLog {
    enum class Level { Info, Error }

    fun interface Sink {
        fun log(level: Level, tag: String, message: String)
    }

    @Volatile
    var sink: Sink = Sink { _, _, _ -> }

    fun info(tag: String, message: String) = sink.log(Level.Info, tag, message)

    fun error(tag: String, message: String) = sink.log(Level.Error, tag, message)
}
