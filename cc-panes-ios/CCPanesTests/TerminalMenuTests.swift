import XCTest
@testable import CCPanes

/// 屏幕底部选项菜单的识别（Claude Code / Codex），以及点选时发出的按键。
final class TerminalMenuTests: XCTestCase {
    func testClaudePermissionPromptInsideBox() throws {
        let screen = [
            "⏺ Bash(rm -rf build)",
            "╭──────────────────────────────────────────────────────────╮",
            "│ Bash command                                             │",
            "│                                                          │",
            "│   rm -rf build                                           │",
            "│                                                          │",
            "│ Do you want to proceed?                                  │",
            "│ ❯ 1. Yes                                                 │",
            "│   2. Yes, and don't ask again for rm commands in /x      │",
            "│   3. No, and tell Claude what to do differently (esc)    │",
            "╰──────────────────────────────────────────────────────────╯",
        ]
        let menu = try XCTUnwrap(TerminalMenu.detect(screen: screen))
        XCTAssertEqual(menu.title, "Do you want to proceed?")
        XCTAssertEqual(menu.options.map(\.number), [1, 2, 3])
        XCTAssertEqual(menu.options[0].label, "Yes")
        XCTAssertEqual(menu.options[2].label, "No, and tell Claude what to do differently (esc)")
        XCTAssertEqual(menu.selected, 0)
    }

    func testClaudeModelPickerWithCursorOnSecondItem() throws {
        let screen = [
            " Select model",
            " Switch between Claude models. Applies to this session and future Claude Code sessions.",
            "",
            "   1. Default (recommended)   Opus 4.x for up to 50% of usage limits",
            " ❯ 2. Opus                    Opus 4.x for complex work ✔",
            "   3. Sonnet                  Sonnet 4.x for daily use",
            "   4. Haiku                   Haiku 4.x for simple tasks",
            "",
            " Enter to confirm · Esc to exit",
        ]
        let menu = try XCTUnwrap(TerminalMenu.detect(screen: screen))
        XCTAssertEqual(menu.options.count, 4)
        XCTAssertEqual(menu.selected, 1)
        XCTAssertEqual(menu.title, "Switch between Claude models. Applies to this session and future Claude Code sessions.")
        XCTAssertEqual(menu.options[1].label, "Opus  Opus 4.x for complex work ✔")
        // 从第 2 项挪到第 4 项：两下 ↓ 再回车；回到第 1 项：一下 ↑
        XCTAssertEqual(menu.keys(toSelect: 3, applicationCursor: false), ["\u{1b}[B", "\u{1b}[B", "\r"])
        XCTAssertEqual(menu.keys(toSelect: 0, applicationCursor: true), ["\u{1b}OA", "\r"])
        XCTAssertEqual(menu.keys(toSelect: 1, applicationCursor: false), ["\r"])
    }

    func testCodexApprovalMenu() throws {
        let screen = [
            "  Would you like to run the following command?",
            "  $ cargo test",
            "",
            "› 1. Yes, proceed (y)",
            "  2. Yes, and don't ask again for this command (a)",
            "  3. No, and tell Codex what to do differently (esc)",
            "",
            "  Press enter to confirm or esc to cancel",
        ]
        let menu = try XCTUnwrap(TerminalMenu.detect(screen: screen))
        XCTAssertEqual(menu.options.map(\.label).first, "Yes, proceed (y)")
        XCTAssertEqual(menu.title, "$ cargo test")
    }

    func testPlainNumberedListInAnswerIsNotAMenu() {
        let screen = [
            "⏺ 下一步建议：",
            "  1. 先跑测试",
            "  2. 再提交",
            "  3. 最后发版",
            "",
            "───────────────────────────────",
            "> ",
            "───────────────────────────────",
            "  ⏵⏵ bypass permissions on",
        ]
        XCTAssertNil(TerminalMenu.detect(screen: screen))
    }

    func testOldMenuFarAboveTheBottomIsIgnored() {
        var screen = ["❯ 1. Yes", "  2. No"]
        screen += (0..<12).map { "output line \($0)" }
        XCTAssertNil(TerminalMenu.detect(screen: screen))
    }

    func testSlashCommandsPerCli() {
        XCTAssertTrue(SlashCommands.commands(for: "claude").contains { $0.name == "/model" })
        XCTAssertTrue(SlashCommands.commands(for: "codex").contains { $0.name == "/approvals" })
        XCTAssertTrue(SlashCommands.commands(for: nil).contains { $0.name == "/compact" })
    }

    func testSlashQueryOnlyWhileTypingACommand() {
        XCTAssertEqual(SlashCommands.query(in: "/"), "/")
        XCTAssertEqual(SlashCommands.query(in: "/Mo"), "/mo")
        for text in ["", "hello", "看下 /model", "/model opus", "/a\nb"] {
            XCTAssertNil(SlashCommands.query(in: text), text)
        }
    }

    func testSlashMatchesPutPrefixFirst() {
        let all = SlashCommands.commands(for: "claude")
        XCTAssertEqual(SlashCommands.matches("/", in: all), all)
        XCTAssertEqual(SlashCommands.matches("/m", in: all).prefix(3).map(\.name), ["/model", "/mcp", "/memory"])
        XCTAssertTrue(SlashCommands.matches("/users/me", in: all).isEmpty)
    }

    func testRiskySlashCommandsAskFirst() {
        let risky = SlashCommands.commands(for: "claude").filter(\.needsConfirm).map(\.name)
        XCTAssertEqual(risky, ["/clear", "/init"])
    }
}
