pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode = RepositoriesMode.FAIL_ON_PROJECT_REPOS
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "cc-panes-android"

// 模块划分对应 iOS 共享层的目录：core = App + Core，其余各一块；app = 手机外壳 + 各 tab。
include(":core", ":terminal", ":chat", ":contacts", ":local", ":app")
