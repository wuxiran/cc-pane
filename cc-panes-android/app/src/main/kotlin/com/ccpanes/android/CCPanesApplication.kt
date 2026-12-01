package com.ccpanes.android

import android.app.Application

/** 进程入口：只负责建 [AppContainer]。 */
class CCPanesApplication : Application() {
    lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        container = AppContainer(this)
    }
}
