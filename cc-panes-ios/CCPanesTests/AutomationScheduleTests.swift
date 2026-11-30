import XCTest
@testable import CCPanes

/// 定时任务：cron 预设互转与桌面 `automationsCron.ts` 同口径；后端 JSON（含旧定义缺字段）能解码。
final class AutomationScheduleTests: XCTestCase {
    func testPresetsRoundTripThroughCron() {
        let cases: [(AutomationSchedule, String)] = [
            (.daily("08:30"), "30 8 * * *"),
            (.weekdays("09:00"), "0 9 * * 1-5"),
            (.weekly(5, "17:30"), "30 17 * * 5"),
            (AutomationSchedule(preset: .hourly, time: "09:00", weekday: 1, cron: ""), "0 * * * *"),
        ]
        for (schedule, cron) in cases {
            XCTAssertEqual(schedule.cronExpression, cron)
            XCTAssertEqual(AutomationSchedule.parse(cron).preset, schedule.preset, cron)
            XCTAssertEqual(AutomationSchedule.parse(cron).cronExpression, cron)
        }
    }

    func testUnknownCronFallsBackToCustom() {
        let parsed = AutomationSchedule.parse("*/5 * * * *")
        XCTAssertEqual(parsed.preset, .custom)
        XCTAssertEqual(parsed.cronExpression, "*/5 * * * *")
        XCTAssertEqual(AutomationSchedule.describe("*/5 * * * *"), "*/5 * * * *")
        XCTAssertEqual(AutomationSchedule.parse("0 9 * * 7").preset, .custom)
    }

    func testDescribeMatchesDesktopWording() {
        XCTAssertEqual(AutomationSchedule.describe("0 9 * * 1-5"), "工作日 09:00")
        XCTAssertEqual(AutomationSchedule.describe("30 17 * * 5"), "每周五 17:30")
        XCTAssertEqual(AutomationSchedule.describe("0 * * * *"), "每小时")
    }

    func testNextRunUsesTodayTomorrow() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        let now = calendar.date(from: DateComponents(year: 2026, month: 11, day: 29, hour: 8))!
        let millis = { (date: Date) in Int64(date.timeIntervalSince1970 * 1000) }
        XCTAssertEqual(AutomationSchedule.describeNextRun(millis(now.addingTimeInterval(3600)), now: now, calendar: calendar), "今天 09:00")
        XCTAssertEqual(AutomationSchedule.describeNextRun(millis(now.addingTimeInterval(86_400)), now: now, calendar: calendar), "明天 08:00")
        XCTAssertEqual(AutomationSchedule.describeNextRun(nil, now: now, calendar: calendar), "—")
    }

    func testDecodesLegacyDefinitionWithDefaults() throws {
        let json = #"{"id":"a","name":"n","prompt":"p","cwd":"/x","engineId":"claude","schedule":"0 9 * * *"}"#
        let def = try JSONDecoder().decode(AutomationDef.self, from: Data(json.utf8))
        XCTAssertTrue(def.enabled)
        XCTAssertEqual(def.graceMinutes, 10)
        XCTAssertEqual(def.timeoutMinutes, 30)
        XCTAssertNil(def.nextRunAt)
    }

    func testDraftKeepsCreatedAtAndTrims() {
        var draft = AutomationDraft(engineId: "claude", workspaceName: "", cwd: " /x ")
        draft.name = " 巡检 "
        draft.prompt = "跑测试"
        draft.createdAt = 42
        XCTAssertTrue(draft.canSave)
        let def = draft.def
        XCTAssertEqual(def.name, "巡检")
        XCTAssertEqual(def.cwd, "/x")
        XCTAssertNil(def.workspaceName)
        XCTAssertEqual(def.createdAt, 42)
        XCTAssertEqual(def.schedule, "0 9 * * *")
    }
}
