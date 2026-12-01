package com.ccpanes.core

/**
 * 本机设备的称呼（文案用）。iOS 用它在编译期区分 iPhone / iPad 两个 App；
 * Android 只有手机一个形态，这里是常量。图标见 `design` 包。
 */
object BuildTarget {
    const val isPad: Boolean = false

    /** 本机设备名：「本机 Android」。 */
    const val deviceName: String = "Android"

    /** 口语称呼：「在手机上」。 */
    const val deviceNoun: String = "手机"
}

/** 配对时报给电脑端的设备名来源（Android 实现取 `Build.MODEL`，见 `platform.AndroidDeviceName`）。 */
fun interface DeviceNameProvider {
    fun deviceName(): String
}
