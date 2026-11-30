import Foundation

/// 输入区底栏的会话控件（对齐桌面 `ChatSessionControls`）：
/// - 合并模型选择器：模型 + 推理档位（`thought_level` 配置项）+ 底部模式；
/// - 「+」菜单里的模式组（桌面 `ChatAddMenu` 同样带模式单选）；
/// - 其余 select 配置项各一个紧凑下拉。
/// 纯 UI 层派生：只读 `AcpChatSnapshot`（含 raw 里的 `description`，Core 模型没带），不改数据层。
struct ChatPickerChoice: Identifiable, Equatable, Hashable {
    var id: String
    var name: String
    var description: String?
}

struct ChatPickerGroup: Identifiable, Equatable {
    enum Target: Equatable, Hashable {
        case mode
        case model
        case config(String)
    }

    var target: Target
    var title: String
    var symbol: String
    var current: String?
    var choices: [ChatPickerChoice]

    var id: String {
        switch target {
        case .mode: "mode"
        case .model: "model"
        case .config(let id): "config:" + id
        }
    }

    var currentName: String? { choices.first { $0.id == current }?.name ?? current }
}

struct ChatSessionControls: Equatable {
    var model: ChatPickerGroup?
    var effort: ChatPickerGroup?
    var mode: ChatPickerGroup?
    var extras: [ChatPickerGroup] = []

    var isEmpty: Bool { model == nil && effort == nil && mode == nil && extras.isEmpty }

    /// 模型按钮的文字：「模型 · 档位」（桌面 ChatModelPicker 触发器同款）。
    var modelLabel: String? {
        let parts = [model?.currentName, effort?.currentName].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    init(model: ChatPickerGroup? = nil, effort: ChatPickerGroup? = nil, mode: ChatPickerGroup? = nil,
         extras: [ChatPickerGroup] = []) {
        self.model = model
        self.effort = effort
        self.mode = mode
        self.extras = extras
    }

    init(snapshot: AcpChatSnapshot?) {
        guard let snapshot else { self.init(); return }
        let raw = snapshot.raw
        let modeDescriptions = Self.descriptions(raw["modes"]?["availableModes"], key: "id")
        let modelDescriptions = Self.descriptions(raw["models"]?["availableModels"], key: "modelId")

        // legacy modes / models 优先（Core 已据此隐藏同类别的 configOptions，切换走 setMode / setModel）
        var mode: ChatPickerGroup?
        var model: ChatPickerGroup?
        if !snapshot.modes.isEmpty {
            mode = ChatPickerGroup(target: .mode, title: "模式", symbol: "slider.horizontal.3",
                                   current: snapshot.currentModeId,
                                   choices: snapshot.modes.map { ChatPickerChoice(id: $0.id, name: $0.name,
                                                                                  description: modeDescriptions[$0.id]) })
        }
        if !snapshot.models.isEmpty {
            model = ChatPickerGroup(target: .model, title: "模型", symbol: "cpu",
                                    current: snapshot.currentModelId,
                                    choices: snapshot.models.map { ChatPickerChoice(id: $0.id, name: $0.name,
                                                                                    description: modelDescriptions[$0.id]) })
        }

        var effort: ChatPickerGroup?
        var extras: [ChatPickerGroup] = []
        let rawConfigs = raw["configOptions"]?.array ?? []
        for option in snapshot.configOptions where !option.choices.isEmpty {
            let rawOption = rawConfigs.first { ($0["id"]?.string ?? $0["configId"]?.string) == option.configId }
            let descriptions = Self.descriptions(rawOption?["options"], key: "value")
            let group = ChatPickerGroup(
                target: .config(option.configId),
                title: option.category == "thought_level" ? "思维深度" : option.name,
                symbol: Self.symbol(category: option.category),
                current: option.currentValue,
                choices: option.choices.map { ChatPickerChoice(id: $0.id, name: $0.name, description: descriptions[$0.id]) })
            switch option.category {
            case "mode" where mode == nil: mode = group
            case "model" where model == nil: model = group
            case "thought_level" where effort == nil: effort = group
            default: extras.append(group)
            }
        }
        self.init(model: model, effort: effort, mode: mode, extras: extras)
    }

    /// 桌面 ConfigOptionSelectors 的类别图标（lucide → SF Symbols）。
    static func symbol(category: String?) -> String {
        switch category {
        case "mode": "slider.horizontal.3"
        case "model": "cpu"
        case "thought_level": "brain"
        case "model_config": "gauge.with.dots.needle.33percent"
        default: "gearshape"
        }
    }

    private static func descriptions(_ list: JSONValue?, key: String) -> [String: String] {
        var out: [String: String] = [:]
        for entry in list?.array ?? [] {
            guard let id = entry[key]?.string, let text = entry["description"]?.string,
                  !text.trimmingCharacters(in: .whitespaces).isEmpty else { continue }
            out[id] = text
        }
        return out
    }
}

/// 底栏空间不够时怎么收：先把「其余配置项」收进「⋯」，再连模型按钮也收进去——只折叠、不截断文字。
enum ChatToolbarFold: Int, CaseIterable, Equatable {
    /// 模型按钮 + 每个配置项各一个下拉。
    case full
    /// 模型按钮 + 「⋯」（其余配置项）。
    case extrasFolded
    /// 只有「⋯」（模型 / 档位 / 模式 / 其余配置项都在里面）。
    case allFolded

    /// 按控件内容给出 ViewThatFits 依次尝试的形态（去掉没意义的档）。
    static func candidates(for controls: ChatSessionControls) -> [ChatToolbarFold] {
        let hasModel = controls.model != nil || controls.effort != nil
        var out: [ChatToolbarFold] = []
        if hasModel || !controls.extras.isEmpty { out.append(.full) }
        if hasModel && !controls.extras.isEmpty { out.append(.extrasFolded) }
        if hasModel || !controls.extras.isEmpty { out.append(.allFolded) }
        return out
    }

    /// 「⋯」里该列出的分组（顺序同桌面：模型 → 档位 → 模式 → 其余）。
    func overflowGroups(_ controls: ChatSessionControls) -> [ChatPickerGroup] {
        switch self {
        case .full: []
        case .extrasFolded: controls.extras
        case .allFolded: [controls.model, controls.effort, controls.mode].compactMap { $0 } + controls.extras
        }
    }
}
