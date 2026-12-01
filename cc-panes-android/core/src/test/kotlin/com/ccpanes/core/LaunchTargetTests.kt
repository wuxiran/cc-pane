package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull

/** 新建会话默认落在工作空间（桌面口径），项目是可选落点。 */
class LaunchTargetTests {
    private fun workspace(json: String) = CoreJson.decodeFromString(Workspace.serializer(), json)

    @Test
    fun testWorkspaceLaunchUsesWorkspacePath() {
        val ws = workspace("""{"name":"book","path":" /Users/me/book ","projects":[{"id":"p1","path":"/Users/me/book/app"}]}""")
        val request = assertNotNull(LaunchTarget(workspace = ws).request)
        assertEquals("/Users/me/book", request.cwd)
        assertEquals("book", request.workspaceName)
        assertEquals("/Users/me/book", request.workspacePath)
        assertEquals("book", request.title)
    }

    @Test
    fun testWorkspaceWithoutPathFallsBackToFirstLocalProject() {
        val ws = workspace("""{"name":"w","projects":[{"id":"s","path":"ssh://h/x","ssh":{"host":"h"}},{"id":"p","path":"/a/b"}]}""")
        val request = assertNotNull(LaunchTarget(workspace = ws).request)
        assertEquals("/a/b", request.cwd)
        assertNull(request.workspacePath)
        assertEquals(listOf("p"), LaunchTarget(workspace = ws).localProjects.map { it.id })
    }

    @Test
    fun testWorkspaceWithNothingCannotLaunch() {
        val ws = workspace("""{"name":"empty","path":"  ","projects":[]}""")
        assertNull(LaunchTarget(workspace = ws).request)
        assertFailsWith<LaunchUnavailableError> { LaunchTarget(workspace = ws).requireRequest() }
    }

    @Test
    fun testProjectIsOptionalOverride() {
        val ws = workspace("""{"name":"book","path":"/w","projects":[{"id":"p1","path":"/w/app","alias":"App"}]}""")
        val target = LaunchTarget(computerId = "c", workspace = ws).with(ws.projects[0])
        val request = assertNotNull(target.request)
        assertEquals("/w/app", request.cwd)
        assertEquals("/w", request.workspacePath)
        assertEquals("App", request.title)
        assertEquals("App", target.title)
        assertNotEquals(target.id, target.with(null).id)
        assertEquals("/w", target.with(null).request?.cwd)
        assertEquals(LaunchRequest("/w/app", "book", "/w", "App"), LaunchRequest(ws.projects[0], "book", "/w"))
        assertEquals("app", LaunchRequest("/w/app", null).title, "标题缺省取 cwd 最后一段")
    }

    /**
     * Agent 对话：未指定工作空间 → Agent Chat 常驻工作空间 → 默认工作空间（桌面 residentAgentChatCwd）；
     * 不可启动 / 已归档的不进候选；项目可选。
     */
    @Test
    fun testChatDefaultsToAgentChatWorkspaceAndProjectIsOptional() {
        val book = workspace("""{"name":"book","path":"/w","projects":[{"id":"p1","path":"/w/app"}]}""")
        val empty = workspace("""{"name":"empty","projects":[]}""")
        val old = workspace("""{"name":"old","path":"/o","archivedAt":"2026-01-01","projects":[]}""")
        val home = workspace("""{"name":"default","path":"/d","isDefault":true,"projects":[]}""")
        val chat = workspace("""{"name":"agent-chat","path":"/ac","isAgentChat":true,"projects":[]}""")
        val all = listOf(book, empty, old, home, chat)
        assertEquals(listOf("agent-chat", "book", "default"), LaunchTarget.chatWorkspaces(all).map { it.name })
        assertEquals("agent-chat", LaunchTarget.defaultChatWorkspace(all)?.name)
        assertEquals("default", LaunchTarget.defaultChatWorkspace(listOf(book, home))?.name)
        assertEquals("book", LaunchTarget.defaultChatWorkspace(listOf(empty, book))?.name)
        assertNull(LaunchTarget.defaultChatWorkspace(listOf(empty, old)))
        assertEquals("Agent Chat", chat.launchLabel)
        val target = LaunchTarget(computerId = "c", workspace = book)
        assertEquals("/w", target.chatCwd)
        assertEquals("/w/app", target.with(book.projects[0]).chatCwd)
    }
}
