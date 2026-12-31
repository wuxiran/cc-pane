import SwiftUI

extension QuotaWindow {
    /// 与桌面状态栏同一套阈值：75% 提醒、90% 危险。
    var color: Color { usedPercent >= 90 ? .red : usedPercent >= 75 ? .orange : .green }
    var percentText: String { "\(Int(usedPercent.rounded()))%" }

    func resetText(now: Date) -> String? {
        guard let resetDate, resetDate > now else { return nil }
        let minutes = Int(resetDate.timeIntervalSince(now)) / 60
        let (days, hours) = (minutes / 1440, minutes % 1440 / 60)
        if days > 0 { return hours > 0 ? "\(days) 天 \(hours) 小时后重置" : "\(days) 天后重置" }
        if hours > 0 { return "\(hours) 小时 \(minutes % 60) 分后重置" }
        return "\(max(1, minutes)) 分钟后重置"
    }
}

/// 「5 小时 78% · 每周 33%」。
struct QuotaInline: View {
    let snapshot: QuotaSnapshot

    var body: some View {
        HStack(spacing: 8) {
            ForEach(snapshot.active(at: .now)) { window in
                (Text(window.name + " ").foregroundStyle(.secondary)
                    + Text(window.percentText).foregroundStyle(window.color).fontWeight(.semibold))
            }
        }
        .font(.caption.monospacedDigit())
        .lineLimit(1)
    }
}

/// 首页顶部：每份配置一行额度，点开看重置时间。
struct HomeQuotaRow: View {
    let items: [ProfileQuota]

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "gauge.with.dots.needle.50percent").foregroundStyle(.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                ForEach(items) { item in
                    HStack {
                        Text(item.name).font(.footnote.weight(.medium)).lineLimit(1)
                        Spacer(minLength: 8)
                        QuotaInline(snapshot: item.snapshot).fixedSize()
                    }
                }
            }
            Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint("查看额度")
    }
}

/// 「额度」页：每份配置（账号）的 5 小时 / 每周用量和重置时间。
struct QuotaView: View {
    let hub: ConnectionHub
    private let store = QuotaStore.shared

    var body: some View {
        let items = store.all(hub.links.map(\.id))
        List {
            ForEach(items) { item in
                Section {
                    ForEach(item.snapshot.active(at: .now)) { windowRow($0) }
                } header: {
                    Text(hub.links.count > 1 ? "\(item.name) · \(hub.name(item.computerId))" : item.name).textCase(nil)
                } footer: {
                    if let ago = shortRelative(dateFromMillis(item.snapshot.observedAt)) {
                        Text(["更新于\(ago)", item.snapshot.planType].compactMap { $0 }.joined(separator: " · "))
                    }
                }
            }
            if !items.isEmpty {
                Text("数字由 Claude / Codex 在每次请求后报告，只包含电脑上开着的会话用到的配置。")
                    .font(.footnote).foregroundStyle(.secondary).listRowBackground(Color.clear)
            }
        }
        .overlay {
            if items.isEmpty {
                if store.loading {
                    ProgressView("正在读取额度…")
                } else {
                    ContentUnavailableView("暂时没有额度数据", systemImage: "gauge.with.dots.needle.0percent",
                                           description: Text("用订阅账号的会话发过一次消息后才有；用 API Key 的没有。"))
                }
            }
        }
        .navigationTitle("额度")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await store.refresh(hub.links, force: true) }
        .task { await store.poll { hub.links } }
    }

    private func windowRow(_ window: QuotaWindow) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(window.name)
                Spacer()
                Text("已用 \(window.percentText)").foregroundStyle(window.color).monospacedDigit()
            }
            ProgressView(value: min(100, max(0, window.usedPercent)), total: 100).tint(window.color)
            if let reset = window.resetText(now: .now) {
                Text(reset).font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}
