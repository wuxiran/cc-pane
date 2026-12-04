import SwiftUI

/// 连接页的「先看看演示」入口：不需要电脑、不联网，进首页看样例数据。
struct DemoEntrySection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Section {
            Button {
                model.enterDemo()
            } label: {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("先看看演示").font(.headline)
                        Text("Try the demo · 不需要电脑").font(.caption).foregroundStyle(.secondary)
                    }
                } icon: {
                    Image(systemName: "play.rectangle.on.rectangle")
                }
            }
            .accessibilityIdentifier("demo.enter")
        } footer: {
            Text("用内置的示例工作空间、终端会话与 Agent 对话体验全部界面。演示不连接任何电脑，输入只在本机回显；随时可在顶部横幅退出。")
        }
    }
}

/// 演示模式横幅：首页顶部常驻，说明是示例数据，点「退出」回到连接页。
struct DemoBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "play.rectangle.fill")
            Text("演示模式 · 示例数据，未连接电脑")
                .lineLimit(1)
                .minimumScaleFactor(0.8)
            Spacer(minLength: 4)
            Button("退出演示") { model.exitDemo() }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .controlSize(.mini)
                .tint(.white.opacity(0.25))
                .accessibilityIdentifier("demo.exit")
        }
        .font(.footnote.weight(.semibold))
        .foregroundStyle(.white)
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity)
        .background(Color.orange.gradient)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("demo.banner")
    }
}

extension View {
    /// 演示模式下在顶部加横幅（不在演示时原样返回）。
    /// 横幅与首页上下排（不用 safeAreaInset：iOS 26 的 TabView 里各 tab 的导航栏不吃外层 inset，会被横幅盖住）。
    func demoBanner(_ active: Bool) -> some View {
        VStack(spacing: 0) {
            if active {
                DemoBanner()
                    .background(Color.orange.gradient, ignoresSafeAreaEdges: .top)
            }
            self
        }
    }
}
