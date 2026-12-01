package com.ccpanes.contacts

import com.ccpanes.chat.get
import com.ccpanes.chat.string
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.MemoryKeyValueStore
import com.ccpanes.core.SessionPhase
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** 对应 iOS `CCPanesTests/ContactsTests.swift`。 */
class ContactsTests {
    private fun json(text: String): JsonElement = Json.parseToJsonElement(text)

    // region 解码

    @Test
    fun decodesContractShape() {
        val list = BotContact.parseList(
            json(
                """
                [{"id":"reviewer","name":"代码评审","avatar":"🧐","color":"#6366f1","engineId":"claude",
                  "personaSummary":"严格评审","status":"ready","remotePolicy":"allowlist",
                  "remoteAllowKinds":["read","search"],"remoteShared":true,"chatId":"bot-reviewer"}]
                """,
            ),
            nodeId = "mac",
        )
        assertEquals(1, list.size)
        val bot = list[0]
        assertEquals("mac/reviewer", bot.id)
        assertEquals("bot-reviewer", bot.chatId)
        assertEquals("🧐", bot.avatarText)
        assertEquals("claude", bot.engineId)
        assertEquals(RemotePolicy.Allowlist, bot.remotePolicy)
        assertEquals("严格评审", bot.personaSummary)
        assertEquals(listOf("read", "search"), bot.remoteAllowKinds)
        assertTrue(bot.remoteShared)
        assertEquals("#6366f1", bot.color)
    }

    @Test
    fun toleratesMissingAndRenamedFields() {
        val list = BotContact.parseList(
            json(
                """
                {"bots":[
                  {"id":"a"},
                  {"botId":"b","displayName":"Bee","engine":"codex","persona":"第一行\n第二行","phase":"generating",
                   "policy":"ask-origin","effectiveCwd":"/w","chatId":"bot-b2","unknownField":1},
                  {"name":"没有 id 的条目被跳过"},
                  {"id":"   "}
                ]}
                """,
            ),
            nodeId = "n",
        )
        assertEquals(listOf("a", "b"), list.map { it.botId })
        val a = list[0]
        assertEquals("a", a.name)
        assertEquals("claude", a.engineId)
        assertEquals(RemotePolicy.AskOrigin, a.remotePolicy, "缺省按契约默认 ask_origin")
        assertNull(a.status)
        assertEquals("A", a.avatarText)
        val b = list[1]
        assertEquals("Bee", b.name)
        assertEquals("codex", b.engineId)
        assertEquals("第一行", b.personaSummary, "完整人设只取首行")
        assertEquals("generating", b.status)
        assertEquals(RemotePolicy.AskOrigin, b.remotePolicy)
        assertEquals("/w", b.cwd)
        assertEquals("bot-b2", b.chatId)
    }

    @Test
    fun nonArrayGarbageYieldsEmpty() {
        assertTrue(BotContact.parseList(json("""{"code":"X"}"""), nodeId = "n").isEmpty())
        assertTrue(BotContact.parseList(JsonNull, nodeId = "n").isEmpty())
    }

    @Test
    fun wrongTypedFieldsAreTreatedAsMissing() {
        val bot = BotContact.parse(
            json("""{"id":"x","name":7,"remoteShared":"no","pendingPermissions":"3","lastSeq":12,"updatedAt":1700000000000,"remoteAllowKinds":["read",1,null]}"""),
            nodeId = "n",
        )!!
        assertEquals("x", bot.name)
        assertTrue(bot.remoteShared)
        assertEquals(0, bot.pendingPermissions)
        assertEquals(12, bot.lastSeq)
        assertEquals(1_700_000_000_000, bot.updatedAt)
        assertEquals(listOf("read"), bot.remoteAllowKinds)
        assertNull(BotContact.parse(json("""{"id":42}"""), nodeId = "n"), "id 不是字符串 = 没有 id")
    }

    @Test
    fun summarizeTruncatesLongPersona() {
        val long = "字".repeat(100)
        assertEquals("字".repeat(80) + "…", BotContact.summarize(long))
        assertEquals("首行", BotContact.summarize("\n\n  首行  \n第二行"))
    }

    @Test
    fun mergesChatSummary() {
        var bot = BotContact.parse(json("""{"id":"r"}"""), nodeId = "n")!!
        bot = bot.merge(
            AcpChatSummary(
                chatId = "bot-r", engineId = "claude", status = "generating", lastSeq = 9,
                updatedAt = 1000, pendingPermissions = 2,
            ),
        )
        assertEquals(2, bot.pendingPermissions)
        assertEquals(9, bot.lastSeq)
        assertEquals("generating", bot.status)
        assertEquals(BotPresence.Waiting, BotPresence.of(bot, nodeOnline = true), "待审批压过工作中")
    }

    // endregion

    // region 策略

    @Test
    fun policyParsingAndDisplay() {
        assertEquals(RemotePolicy.Deny, RemotePolicy.of("deny"))
        assertEquals(RemotePolicy.AskOrigin, RemotePolicy.of("ask_origin"))
        assertEquals(RemotePolicy.AskOrigin, RemotePolicy.of("askOrigin"))
        assertEquals(RemotePolicy.Allowlist, RemotePolicy.of("allowlist"))
        assertEquals(RemotePolicy.Full, RemotePolicy.of("FULL"))
        assertEquals(RemotePolicy.AskOrigin, RemotePolicy.of(null))
        assertEquals(RemotePolicy.Unknown("yolo"), RemotePolicy.of("yolo"))
        assertEquals(listOf("deny", "ask_origin", "allowlist", "full"), RemotePolicy.levels.map { it.raw })
        assertEquals(listOf<RemotePolicy>(RemotePolicy.Full), RemotePolicy.levels.filter { it.isDangerous }, "只有 full 需要红色警示")
        assertEquals("工具全拒", RemotePolicy.Deny.label, "deny = 能聊天、工具全拒（§5.8）")
        assertEquals("完全信任", RemotePolicy.Full.label)
        assertEquals("执行命令", RemotePolicy.kindLabel("execute"))
        assertFalse("*" in RemotePolicy.allowKinds.map { it.id }, "allowlist 不接受通配")
        assertEquals("yolo", RemotePolicy.of("yolo").raw, "未知值原样保留")
    }

    @Test
    fun patchBody() {
        assertEquals(
            buildJsonObject { put("remotePolicy", "ask_origin") },
            BotRemoteChange(policy = RemotePolicy.AskOrigin).body,
        )
        assertEquals(
            buildJsonObject {
                put("remotePolicy", "full")
                put("confirmFull", true)
            },
            BotRemoteChange(policy = RemotePolicy.Full, confirmFull = true).body,
        )
        assertEquals(
            buildJsonObject { put("remoteAllowKinds", buildJsonArray { add(JsonPrimitive("read")) }) },
            BotRemoteChange(allowKinds = listOf("read")).body,
        )
        assertEquals("""{"remotePolicy":"full","confirmFull":true}""", BotRemoteChange(RemotePolicy.Full, confirmFull = true).body.toString())
    }

    @Test
    fun messageBody() {
        val body = ContactsAPI.messageBody(text = "hi", promptId = "p1", device = "Pixel")
        assertEquals("hi", body["text"].string)
        assertEquals("p1", body["promptId"].string)
        assertEquals("Pixel", body["from"]["device"].string)
        assertEquals("/api/bots/a%20b/messages", ContactsAPI.messages("a b"))
        assertEquals("/api/bots/%E8%AF%84%E5%AE%A1", ContactsAPI.bot("评审"))
        assertEquals("/api/bots/a-b_c.1", ContactsAPI.bot("a-b_c.1"))
    }

    // endregion

    // region 在线态

    @Test
    fun presence() {
        fun bot(status: String?): BotContact =
            BotContact.parse(json(status?.let { """{"id":"x","status":"$it"}""" } ?: """{"id":"x"}"""), nodeId = "n")!!
        assertEquals(BotPresence.Online, BotPresence.of(bot("ready"), nodeOnline = true))
        assertEquals(BotPresence.Busy, BotPresence.of(bot("generating"), nodeOnline = true))
        assertEquals(BotPresence.Busy, BotPresence.of(bot("starting"), nodeOnline = true))
        assertEquals(BotPresence.Dormant, BotPresence.of(bot("idle"), nodeOnline = true), "idle = 未启动")
        assertEquals(BotPresence.Dormant, BotPresence.of(bot(null), nodeOnline = true))
        assertEquals(BotPresence.Ended(failed = false), BotPresence.of(bot("exited"), nodeOnline = true))
        assertEquals("失败", BotPresence.of(bot("failed"), nodeOnline = true).label)
        assertEquals(BotPresence.Unreachable, BotPresence.of(bot("ready"), nodeOnline = false))
        assertEquals(SessionPhase.Exited, BotPresence.Unreachable.phase)
    }

    // endregion

    // region 分组排序

    private fun contact(
        node: String,
        id: String,
        name: String,
        status: String? = "ready",
        pending: Int = 0,
        persona: String? = null,
    ) = BotContact(
        nodeId = node, botId = id, name = name, engineId = "claude", personaSummary = persona, status = status,
        remotePolicy = RemotePolicy.AskOrigin, chatId = "bot-$id", pendingPermissions = pending,
    )

    @Test
    fun sectionsOrderCurrentFirstThenOnlineThenUnavailable() {
        val nodes = listOf(
            ContactNode(id = "off", name = "A 离线", isCurrent = false),
            ContactNode(id = "b", name = "B 在线", isCurrent = false),
            ContactNode(id = "cur", name = "Z 当前", isCurrent = true),
            ContactNode(id = "load", name = "C 加载中", isCurrent = false),
        )
        val dirs = mapOf(
            "off" to NodeDirectory(NodeStatus.Offline),
            "b" to NodeDirectory(NodeStatus.Online, bots = listOf(contact("b", "1", "x"))),
            "cur" to NodeDirectory(NodeStatus.Online, bots = emptyList()),
        )
        val sections = ContactsDirectory.sections(nodes, dirs)
        assertEquals(listOf("cur", "b", "load", "off"), sections.map { it.id })
        assertEquals(NodeStatus.Loading, sections[2].directory.status, "未返回的电脑显示加载中")
    }

    @Test
    fun contactsSortedByPresenceThenName() {
        val bots = listOf(
            contact("n", "1", "b-idle"), contact("n", "2", "a-dormant", status = null),
            contact("n", "3", "c-busy", status = "generating"), contact("n", "4", "d-pending", pending = 1),
            contact("n", "5", "a-idle"),
        )
        val sections = ContactsDirectory.sections(
            nodes = listOf(ContactNode(id = "n", name = "n", isCurrent = true)),
            directories = mapOf("n" to NodeDirectory(NodeStatus.Online, bots = bots)),
        )
        assertEquals(listOf("d-pending", "c-busy", "a-idle", "b-idle", "a-dormant"), sections[0].contacts.map { it.name })
    }

    @Test
    fun searchFiltersContactsAndHidesEmptyNodes() {
        val nodes = listOf(
            ContactNode(id = "a", name = "公司台式机", isCurrent = true),
            ContactNode(id = "b", name = "家里", isCurrent = false),
        )
        val dirs = mapOf(
            "a" to NodeDirectory(NodeStatus.Online, bots = listOf(contact("a", "1", "评审", persona = "Rust review"))),
            "b" to NodeDirectory(NodeStatus.Online, bots = listOf(contact("b", "2", "日报"))),
        )
        assertEquals(listOf("a"), ContactsDirectory.sections(nodes, dirs, query = "rust").map { it.id })
        assertEquals(
            listOf("日报"),
            ContactsDirectory.sections(nodes, dirs, query = "家里").flatMap { it.contacts }.map { it.name },
            "按电脑名也能搜到",
        )
        assertEquals(2, ContactsDirectory.sections(nodes, dirs, query = "  ").size)
    }

    @Test
    fun remotePendingExcludesCurrentAndOffline() {
        val nodes = listOf(
            ContactNode(id = "cur", name = "cur", isCurrent = true),
            ContactNode(id = "r", name = "r", isCurrent = false),
            ContactNode(id = "off", name = "off", isCurrent = false),
        )
        val dirs = mapOf(
            "cur" to NodeDirectory(NodeStatus.Online, bots = listOf(contact("cur", "1", "x", pending = 5))),
            "r" to NodeDirectory(
                NodeStatus.Online,
                bots = listOf(contact("r", "2", "y", pending = 2), contact("r", "3", "z", pending = 1)),
            ),
            "off" to NodeDirectory(NodeStatus.Offline, bots = listOf(contact("off", "4", "w", pending = 9))),
        )
        assertEquals(3, ContactsDirectory.remotePending(nodes, dirs))
    }

    // endregion

    // region 已读

    @Test
    fun readMarks() {
        val store = MemoryKeyValueStore()
        val marks = ContactReadMarks(store)
        var bot = contact("n", "1", "x").copy(lastSeq = 10)
        assertFalse(marks.isUnread(bot), "首次见到不标")
        marks.reconcile(listOf(bot))
        bot = bot.copy(lastSeq = 12)
        assertTrue(marks.isUnread(bot))
        marks.markSeen(bot)
        assertFalse(marks.isUnread(bot))
        bot = bot.copy(lastSeq = 3) // 电脑端重启，seq 重新计数
        marks.reconcile(listOf(bot))
        bot = bot.copy(lastSeq = 4)
        assertTrue(marks.isUnread(bot), "回落后新动静照样亮")
        assertTrue(ContactReadMarks(store).isUnread(bot), "已读表落在 KeyValueStore 里，换实例仍在")
    }

    // endregion

    // region HTTP 错误映射

    @Test
    fun httpErrorMapping() {
        assertEquals(NodeStatus.Offline, ContactsHTTPError.Network("x").nodeStatus)
        assertEquals(NodeStatus.TokenRejected, ContactsHTTPError.Unauthorized().nodeStatus)
        assertEquals(NodeStatus.Unsupported, ContactsHTTPError.Status(404).nodeStatus)
        assertEquals(NodeStatus.HostUnavailable, ContactsHTTPError.Status(503, code = "ACP_HOST_UNAVAILABLE").nodeStatus)
        assertEquals(
            "这个 Bot 没有对其他设备共享，无法远程发消息",
            ContactsHTTPError.Status(403, code = "BOT_REMOTE_DENIED", detail = "x").errorDescription,
        )
        for (code in listOf("BOT_NOT_FOUND", "BOT_FULL_CONFIRM_REQUIRED", "MESH_HOPS_EXCEEDED", "MESH_LOOP_DETECTED", "MESH_BUSY")) {
            assertNotNull(ContactsHTTPError.message(code), code)
        }
        assertEquals("boom", ContactsHTTPError.Status(500, code = "WHATEVER", detail = "boom").errorDescription)
        assertEquals("boom", ContactsHTTPError.Status(500, code = "WHATEVER", detail = "boom").message)
        assertEquals(NodeStatus.Error("boom"), ContactsHTTPError.Status(500, detail = "boom").nodeStatus)
        assertEquals("HTTP 500", ContactsHTTPError.Status(500).errorDescription)
    }

    @Test
    fun httpResponseDecoding() {
        assertEquals(json("[1]"), ContactsHTTP.decode(200, "[1]"))
        assertEquals(JsonNull, ContactsHTTP.decode(204, ""), "空响应体 = null")
        assertEquals(ContactsHTTPError.Unauthorized(), runCatching { ContactsHTTP.decode(401, "") }.exceptionOrNull())
        assertEquals(
            ContactsHTTPError.Status(400, code = "BOT_FULL_CONFIRM_REQUIRED", detail = "need confirm"),
            runCatching { ContactsHTTP.decode(400, """{"code":"BOT_FULL_CONFIRM_REQUIRED","message":"need confirm"}""") }.exceptionOrNull(),
        )
        assertEquals(
            ContactsHTTPError.Status(404, code = "Not Found"),
            runCatching { ContactsHTTP.decode(404, """{"error":"Not Found"}""") }.exceptionOrNull(),
            "`{error}` 形状也认",
        )
        assertEquals(ContactsHTTPError.Status(502), runCatching { ContactsHTTP.decode(502, "<html>") }.exceptionOrNull())
    }

    // endregion

    // region 界面用的纯逻辑

    @Test
    fun avatarColorParsingAndStablePalette() {
        assertEquals(0x7C3AED, BotAvatarStyle.parseCssColor("#7c3aed"))
        assertEquals(0xFFAA00, BotAvatarStyle.parseCssColor(" #fa0 "), "#rgb 展开成 #rrggbb")
        assertNull(BotAvatarStyle.parseCssColor("rgb(1,2,3)"), "其他 CSS 写法不认")
        assertNull(BotAvatarStyle.parseCssColor("#12345"))
        assertNull(BotAvatarStyle.parseCssColor("#gggggg"))
        // 与 iOS 同一算法：h = (h*31 + 码点) & 0xFFFF，再对色板取模
        assertEquals(((('o'.code * 31 + 'p'.code) * 31 + 's'.code) and 0xFFFF) % 8, BotAvatarStyle.paletteIndex("ops"))
        assertEquals(BotAvatarStyle.paletteIndex("reviewer"), BotAvatarStyle.paletteIndex("reviewer"))
        assertTrue(BotAvatarStyle.paletteIndex("评审🧐") in 0 until BotAvatarStyle.PALETTE_SIZE)
    }

    @Test
    fun avatarTextUsesEmojiOrFirstCharacter() {
        assertEquals("B", contact("n", "1", "bee").avatarText)
        assertEquals("评", contact("n", "1", "评审").avatarText)
        assertEquals("🧐", contact("n", "1", "🧐 评审").avatarText, "不拆代理对")
        assertEquals("?", contact("n", "1", "").avatarText)
        assertEquals("📰", contact("n", "1", "bee").copy(avatar = "📰").avatarText)
        assertFalse(contact("n", "1", "bee").copy(avatar = "").avatarIsEmoji, "空头像 = 用名字首字")
    }

    @Test
    fun rowSubtitle() {
        val plain = contact("n", "1", "x", status = null)
        assertEquals("Claude · 未启动", contactSubtitle(plain, BotPresence.of(plain, nodeOnline = true)))
        assertEquals("Claude · 电脑离线", contactSubtitle(plain, BotPresence.of(plain, nodeOnline = false)))
        val ready = contact("n", "1", "x")
        assertEquals("Claude", contactSubtitle(ready, BotPresence.of(ready, nodeOnline = true)), "在线且没有人设：只写引擎")
        val persona = contact("n", "1", "x", status = null, persona = "严格评审").copy(engineId = "codex")
        assertEquals("Codex · 严格评审", contactSubtitle(persona, BotPresence.of(persona, nodeOnline = true)))
    }

    @Test
    fun poppedChatsAreTheOnesToMarkSeen() {
        val chat = ContactRoute.Chat("mac/a")
        val detail = ContactRoute.Detail("mac/a")
        assertEquals(listOf("mac/a"), ContactRoute.poppedChats(old = listOf(chat), new = emptyList()))
        assertEquals(emptyList(), ContactRoute.poppedChats(old = listOf(chat), new = listOf(chat, detail)), "从对话进详情：对话还在栈里")
        assertEquals(emptyList(), ContactRoute.poppedChats(old = listOf(detail), new = emptyList()), "退出详情不算")
        assertEquals(listOf("mac/a"), ContactRoute.poppedChats(old = listOf(detail, chat), new = listOf(detail)))
    }

    // endregion
}
