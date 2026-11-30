import Foundation
import Observation

/// 一台电脑上的定时任务（桌面 `AutomationsWorkspace.tsx` 的数据部分）。
/// 列表 + 引擎 + 每个任务的最近一次运行（列表行状态）+ 选中任务的运行历史。
@MainActor
@Observable
final class AutomationsModel {
    private(set) var defs: [AutomationDef] = []
    private(set) var engines: [AcpEngineInfo] = []
    /// 每个任务最近一次运行（列表「最近状态」）。
    private(set) var lastRuns: [String: AutomationRun] = [:]
    private(set) var runs: [AutomationRun] = []
    private(set) var loaded = false
    private(set) var loadError: String?
    var actionError: String?
    var notice: String?
    private(set) var saving = false

    private var api: APIClient?

    init(api: APIClient?) {
        self.api = api
    }

    /// 电脑连上 / 换地址后换客户端（sheet 可能先于连接打开）。
    func attach(_ next: APIClient?) {
        guard next !== api else { return }
        api = next
        loaded = false
    }

    var defaultEngineId: String {
        engines.first(where: \.available)?.id ?? engines.first?.id ?? ""
    }

    func engineLabel(_ id: String) -> String {
        engines.first { $0.id == id }?.label ?? id
    }

    func reload() async {
        guard let api else {
            loadError = "电脑未连接"
            loaded = true
            return
        }
        do {
            let list = try await api.automations()
            defs = list
            loadError = nil
            await loadLastRuns(api: api, ids: list.map(\.id))
        } catch {
            loadError = Self.describe(error)
        }
        if engines.isEmpty { engines = (try? await api.acpEngines()) ?? [] }
        loaded = true
    }

    private func loadLastRuns(api: APIClient, ids: [String]) async {
        let pairs = await withTaskGroup(of: (String, AutomationRun?).self) { group in
            for id in ids {
                group.addTask { (id, try? await api.automationRuns(id).first) }
            }
            var out: [(String, AutomationRun?)] = []
            for await pair in group { out.append(pair) }
            return out
        }
        lastRuns = Dictionary(uniqueKeysWithValues: pairs.compactMap { id, run in run.map { (id, $0) } })
    }

    func loadRuns(_ id: String?) async {
        guard let id, let api else {
            runs = []
            return
        }
        runs = (try? await api.automationRuns(id)) ?? []
        if let first = runs.first { lastRuns[id] = first }
    }

    /// 保存；成功返回保存后的定义。
    func save(_ draft: AutomationDraft) async -> AutomationDef? {
        guard let api else { return nil }
        saving = true
        defer { saving = false }
        do {
            let saved = try await api.saveAutomation(draft.def)
            upsert(saved)
            return saved
        } catch {
            actionError = Self.describe(error)
            return nil
        }
    }

    func setEnabled(_ def: AutomationDef, _ enabled: Bool) async {
        guard let api else { return }
        // 乐观更新：开关立即翻转，失败再回滚。
        upsert(AutomationDef(copying: def, enabled: enabled))
        do {
            upsert(try await api.setAutomationEnabled(def.id, enabled: enabled))
        } catch {
            upsert(def)
            actionError = Self.describe(error)
        }
    }

    func runNow(_ id: String) async {
        guard let api else { return }
        do {
            try await api.runAutomationNow(id)
            notice = "已开始运行"
            // 派发是异步的：稍后拉一次历史，让「运行中 / 已跳过」尽快出现。
            try? await Task.sleep(for: .seconds(2))
            await loadRuns(id)
        } catch {
            actionError = Self.describe(error)
        }
    }

    private func upsert(_ def: AutomationDef) {
        if let index = defs.firstIndex(where: { $0.id == def.id }) {
            defs[index] = def
        } else {
            defs.insert(def, at: 0)
        }
    }

    static func describe(_ error: Error) -> String {
        if case APIError.http(let code, let message) = error {
            if code == 503 { return "电脑端 CC-Panes 没有运行，无法管理定时任务" }
            if code == 404 && message.isEmpty { return "电脑端 CC-Panes 版本较旧，不支持远程管理定时任务" }
        }
        if case APIError.forbidden(let message) = error, message.contains("read-only") {
            return "电脑开启了远程只读，不能修改定时任务"
        }
        return error.localizedDescription
    }
}

extension AutomationDef {
    init(copying def: AutomationDef, enabled: Bool) {
        self = def
        self.enabled = enabled
    }
}
