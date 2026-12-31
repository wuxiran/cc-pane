import SwiftUI

// 侧栏会话卡与小部件，对齐桌面 SessionCard.tsx / SessionStatusGlyph.tsx / WorkspaceColorDot.tsx / WorkspaceBadges.tsx。

enum SidebarStyle {
    static let panelWidth: CGFloat = 300
    static let activityWidth: CGFloat = 52
    static let rowRadius: CGFloat = 8

    static func color(_ tone: DesktopStatus.Tone) -> Color {
        switch tone {
        case .danger: .red
        case .warning: .orange
        case .accent2: .blue
        case .tertiary: Color(uiColor: .systemGray)
        case .success: .green
        }
    }

    static func color(_ tint: ProjectAvatar.Tint) -> Color {
        switch tint {
        case .blue: .blue
        case .green: .green
        case .purple: .purple
        case .amber: .orange
        case .pink: .pink
        case .cyan: .cyan
        case .red: .red
        }
    }

    /// 工作空间颜色预设（未知值回落灰）。
    static func workspaceColor(_ name: String) -> Color {
        switch name {
        case "red": .red
        case "amber": .orange
        case "green": .green
        case "blue": .blue
        case "purple": .purple
        case "pink": .pink
        case "cyan": .cyan
        default: .gray
        }
    }

    /// 选中（当前聚焦分屏里的）卡片：浮起底色 + 细描边，不用左竖条。
    static let activeFill = Color(uiColor: .tertiarySystemFill)
}

/// 状态字形：形状（圆 / 菱形 / 三角）+ 实心/空心 + 颜色 + 状态词。
struct SidebarStatusGlyph: View {
    let shape: DesktopStatus.Shape
    let filled: Bool
    let color: Color
    var label: String?
    var pulsing = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dim = false

    init(status: DesktopStatus, label: String? = nil) {
        shape = status.shape
        filled = status.filled
        color = SidebarStyle.color(status.tone)
        self.label = label ?? status.label
        pulsing = status.pulsing
    }

    init(shape: DesktopStatus.Shape, filled: Bool, color: Color, label: String?) {
        self.shape = shape
        self.filled = filled
        self.color = color
        self.label = label
    }

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: symbol)
                .font(.system(size: 8, weight: .bold))
                .foregroundStyle(color)
                .opacity(pulsing && !reduceMotion && dim ? 0.35 : 1)
                .animation(pulsing && !reduceMotion ? .easeInOut(duration: 0.9).repeatForever() : nil, value: dim)
                .onAppear { if pulsing { dim = true } }
            if let label, !label.isEmpty {
                Text(label).font(.caption2).foregroundStyle(color).lineLimit(1)
            }
        }
        .fixedSize()
    }

    private var symbol: String {
        switch shape {
        case .circle: filled ? "circle.fill" : "circle"
        case .diamond: filled ? "diamond.fill" : "diamond"
        case .triangle: filled ? "triangle.fill" : "triangle"
        }
    }
}

/// 项目头像：16pt 圆角方块，缩写 + 按项目名稳定取色（浅底 + 描边）。
struct ProjectAvatarView: View {
    let name: String

    var body: some View {
        let color = SidebarStyle.color(ProjectAvatar.tint(name))
        Text(ProjectAvatar.initials(name))
            .font(.system(size: 9, weight: .semibold))
            .foregroundStyle(color)
            .frame(width: 16, height: 16)
            .background(color.opacity(0.16), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(color.opacity(0.3), lineWidth: 1))
            .accessibilityHidden(true)
    }
}

/// 会话卡：项目头像 · 项目名 … 置顶 · ×N · 状态 · 相对时间 / 会话标题 … 用过的引擎 / 你最后说的话（有才显示）。
struct SidebarSessionCard: View {
    let row: SidebarRow
    var status: SidebarStatusGlyph?
    var time: Date?
    let now: Date
    var active = false
    var schedules = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                if !row.projectName.isEmpty { ProjectAvatarView(name: row.projectName) }
                Text(row.projectName).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 4)
                if row.pinned {
                    Image(systemName: "pin").font(.caption2).foregroundStyle(.tertiary)
                }
                TabScheduleMark(count: schedules)
                if row.sessionCount > 1 {
                    Text("×\(row.sessionCount)").font(.caption2).foregroundStyle(.tertiary)
                }
                status
                if let time {
                    Text(SidebarText.compactRelative(time, now: now))
                        .font(.caption2).monospacedDigit().foregroundStyle(.tertiary)
                }
            }
            HStack(spacing: 8) {
                Text(row.title).font(.subheadline.weight(.medium)).foregroundStyle(.primary).lineLimit(1)
                Spacer(minLength: 4)
                HStack(spacing: 4) {
                    ForEach(row.engines, id: \.self) { engine in
                        Image(systemName: CLIGlyph.symbol(engine))
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(CLIGlyph.tint(engine))
                    }
                }
            }
            if let prompt = row.lastPrompt {
                Text(prompt).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background {
            if active {
                RoundedRectangle(cornerRadius: SidebarStyle.rowRadius, style: .continuous)
                    .fill(SidebarStyle.activeFill)
                    .overlay(RoundedRectangle(cornerRadius: SidebarStyle.rowRadius, style: .continuous)
                        .strokeBorder(Color(uiColor: .separator), lineWidth: 0.5))
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: SidebarStyle.rowRadius, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityLabel([row.title, row.lastPrompt ?? "", row.projectName, status?.label ?? "",
                             schedules > 0 ? "\(schedules) 条定时任务" : ""].filter { !$0.isEmpty }
            .joined(separator: " · "))
        .accessibilityAddTraits(active ? .isSelected : [])
    }
}

/// 工作空间行尾徽章：WSL（accent）/ Provider 名（中性）。
struct SidebarBadge: View {
    let text: String
    var accent = false

    var body: some View {
        Text(text)
            .font(.system(size: 10, weight: accent ? .semibold : .medium))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .foregroundStyle(accent ? Color.accentColor : .secondary)
            .background((accent ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.08)), in: Capsule())
            .lineLimit(1)
            .fixedSize()
    }
}

/// 小节标题：弱化小字，不大写、不加粗（桌面 sidebarSectionTitleClass）。
struct SidebarSectionTitle: View {
    let text: String

    var body: some View {
        Text(text).font(.caption.weight(.medium)).foregroundStyle(.tertiary).textCase(nil)
    }
}

/// 行尾常驻「⋯」：点按即弹出与长按相同的菜单（长按不好发现）。点按区 30×30。
struct SidebarMoreButton<Content: View>: View {
    let label: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        Menu(content: content) {
            Image(systemName: "ellipsis")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 30, height: 30)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .accessibilityLabel(label)
    }
}
