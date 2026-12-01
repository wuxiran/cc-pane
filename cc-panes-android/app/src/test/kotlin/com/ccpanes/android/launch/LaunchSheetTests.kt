package com.ccpanes.android.launch

import com.ccpanes.core.CoreJson
import com.ccpanes.core.LaunchRecord
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.MemoryKeyValueStore
import com.ccpanes.core.DeviceInfo
import com.ccpanes.core.MacPrivacyHint
import com.ccpanes.core.Workspace
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.junit.Test

/**
 * 启动 sheet 的文案逻辑。`LaunchTarget` / `MacPrivacyHint` 本体在 `:core`，
 * iOS 的 LaunchTargetTests / MacPrivacyHintTests 已移植在 `:core` 的测试里；这里只测本层加的部分。
 */
class LaunchSheetTests {
    private fun workspace(json: String) = CoreJson.decodeFromString(Workspace.serializer(), json)

    @Test
    fun testLaunchSubtitle() {
        val ws = workspace("""{"name":"book","path":"/Users/me/book","projects":[{"id":"p1","path":"/Users/me/book/app"}]}""")
        val target = LaunchTarget(workspace = ws)
        assertEquals("工作空间 · ~/book", launchSubtitle(target))
        assertEquals("book · ~/book/app", launchSubtitle(target.with(project = ws.projects[0])))
        val empty = workspace("""{"name":"empty","projects":[]}""")
        assertEquals("工作空间 · 未设置路径", launchSubtitle(LaunchTarget(workspace = empty)))
        val chat = workspace("""{"name":"agent-chat","path":"/ac","isAgentChat":true,"projects":[{"id":"p","path":"/ac/x"}]}""")
        assertEquals("Agent Chat · /ac/x", launchSubtitle(LaunchTarget(workspace = chat).with(project = chat.projects[0])))
    }

    @Test
    fun testRecordTitleAndMeta() {
        val now = Instant.parse("2026-11-27T10:04:00Z")
        val record = LaunchRecord(
            cliTool = "codex", launchedAt = "2026-11-27T09:59:00.649625+00:00",
            resumeSessionId = "0123456789abcdef", lastPrompt = "修一下登录",
        )
        assertEquals("修一下登录", launchRecordTitle(record))
        assertEquals("Codex · 5 分钟前", launchRecordMeta(record, now))
        val bare = LaunchRecord(resumeSessionId = "0123456789abcdef", lastPrompt = "")
        assertEquals("会话 01234567…", launchRecordTitle(bare))
        assertEquals("Claude", launchRecordMeta(bare, now))
    }

    /** 与 iOS 同一散列（djb2，按 Unicode 标量，32 位回绕）：同名项目两端同色。 */
    @Test
    fun testMonogramIndexIsStableDjb2() {
        assertEquals((5381u % 10u).toInt(), projectMonogramIndex(""))
        assertEquals(((5381u * 33u + 'a'.code.toUInt()) % 10u).toInt(), projectMonogramIndex("a"))
        assertEquals(projectMonogramIndex("cc-pane"), projectMonogramIndex("cc-pane"))
        assertTrue(projectMonogramIndex("一个很长很长的项目名称用来触发三十二位回绕😀") in 0..9)
    }

    @Test
    fun testHintVisibilityFollowsDismissal() {
        val store = MemoryKeyValueStore()
        val denied = CoreJson.decodeFromString(DeviceInfo.serializer(), """{"macPrivacy":{"fullDiskAccess":"denied"}}""")
        assertTrue(macPrivacyHintVisible("c1", denied, store))
        store.setBool(MacPrivacyHint.dismissKey("c1"), true)
        assertFalse(macPrivacyHintVisible("c1", denied, store))
        assertTrue(macPrivacyHintVisible("c2", denied, store), "按电脑分别记")
        assertFalse(macPrivacyHintVisible("c3", null, store))
    }
}
