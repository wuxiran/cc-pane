package com.ccpanes.core.platform

import android.os.Build
import android.util.Log
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.CoreLog
import com.ccpanes.core.DeviceNameProvider

/** 配对时报给电脑端的设备名：「厂商 型号」（型号已含厂商名时不重复），取不到时回落 `Android`。 */
object AndroidDeviceName : DeviceNameProvider {
    override fun deviceName(): String = format(Build.MANUFACTURER, Build.MODEL)

    internal fun format(manufacturer: String?, model: String?): String {
        val maker = manufacturer?.trim().orEmpty()
        val name = model?.trim().orEmpty()
        return when {
            name.isEmpty() -> maker.ifEmpty { BuildTarget.deviceName }
            maker.isEmpty() || name.startsWith(maker, ignoreCase = true) -> name
            else -> "${maker.replaceFirstChar { it.uppercase() }} $name"
        }
    }
}

/** 把 [CoreLog] 接到 logcat（App 启动时调一次）。 */
fun installAndroidLog() {
    CoreLog.sink = CoreLog.Sink { level, tag, message ->
        when (level) {
            CoreLog.Level.Info -> Log.i("ccpanes/$tag", message)
            CoreLog.Level.Error -> Log.e("ccpanes/$tag", message)
        }
    }
}
