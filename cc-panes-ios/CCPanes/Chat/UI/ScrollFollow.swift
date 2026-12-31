import SwiftUI

/// 流式输出时要不要跟到底：停在底部就跟随；用户往上翻了就停在原处，新内容只点亮「回到底部」。
struct ScrollFollow: Equatable {
    /// 滚动区的几何（`onScrollGeometryChange` 给出）。
    struct Geometry: Equatable {
        var offset: CGFloat
        var contentHeight: CGFloat
        /// 滚动区整个高度（含被导航栏 / 输入区盖住的部分）。
        var containerHeight: CGFloat
        var bottomInset: CGFloat

        /// 离内容末尾还有多远（≤ 0 = 到底）。
        var distanceToBottom: CGFloat { contentHeight + bottomInset - offset - containerHeight }
    }

    /// 这次滚动是谁引起的。
    enum Cause { case gesture, animation, layout }

    static let threshold: CGFloat = 32
    /// 离底部这么近就算停在底部（回弹、取整的误差）。
    static let atBottom: CGFloat = 2

    private(set) var following = true
    private(set) var hasNew = false

    /// 几何变化。内容变长、键盘弹出也会让末尾离开屏幕，那不是用户在翻：只有用户自己往上滚了才停止跟随。
    mutating func moved(from old: Geometry, to new: Geometry, cause: Cause) {
        let up = new.offset < old.offset - 0.5
        if new.distanceToBottom <= Self.threshold {
            // 手指慢慢往上拖，还没拖出 32pt 就要松手让位：流式内容每一批都滚到底的话永远拖不出去。
            // 停下后要自己往回滚（或真到了底）才重新跟随，内容变长不算。
            if up, cause == .gesture, new.distanceToBottom > Self.atBottom {
                following = false
            } else if new.offset > old.offset || new.distanceToBottom <= Self.atBottom {
                following = true
                hasNew = false
            }
            return
        }
        guard up else { return }
        switch cause {
        case .gesture: following = false
        case .animation:
            // 点状态栏回顶部没有手势，只有动画。审批卡收起等也会带出小幅上移的动画，要离开半屏以上才算。
            let sameSize = new.contentHeight == old.contentHeight && new.containerHeight == old.containerHeight
                && new.bottomInset == old.bottomInset
            if sameSize, new.distanceToBottom > new.containerHeight / 2 { following = false }
        case .layout: break
        }
    }

    /// 可见高度变了（键盘、审批卡弹出）把末尾挡住：正跟随时要重新滚到底。
    func needsRealign(from old: Geometry, to new: Geometry) -> Bool {
        following && new.distanceToBottom > Self.threshold
            && (new.containerHeight != old.containerHeight || new.bottomInset != old.bottomInset)
    }

    /// 来了新内容。返回 true = 应滚到底；`force` = 用户自己刚发的消息。
    mutating func contentArrived(force: Bool = false) -> Bool {
        if force { following = true }
        hasNew = !following
        return following
    }

    /// 点了「回到底部」。
    mutating func returnToBottom() {
        following = true
        hasNew = false
    }
}

extension View {
    /// 加在 ScrollView 上：跟踪是否停在底部，离开底部时右下角给「回到底部」。
    func followsBottom(_ follow: Binding<ScrollFollow>, toBottom: @escaping () -> Void) -> some View {
        modifier(ScrollFollowModifier(follow: follow, toBottom: toBottom))
    }
}

private struct ScrollFollowModifier: ViewModifier {
    @Binding var follow: ScrollFollow
    let toBottom: () -> Void
    @State private var phase: ScrollPhase = .idle

    private var cause: ScrollFollow.Cause {
        switch phase {
        case .idle: .layout
        case .animating: .animation
        default: .gesture
        }
    }

    func body(content: Content) -> some View {
        content
            .onScrollPhaseChange { _, next in phase = next }
            .onScrollGeometryChange(for: ScrollFollow.Geometry.self) { geometry in
                ScrollFollow.Geometry(offset: geometry.contentOffset.y, contentHeight: geometry.contentSize.height,
                                      containerHeight: geometry.bounds.height,
                                      bottomInset: geometry.contentInsets.bottom)
            } action: { old, new in
                var next = follow
                next.moved(from: old, to: new, cause: cause)
                if next != follow { follow = next }
                if next.needsRealign(from: old, to: new) { toBottom() }
            }
            .overlay(alignment: .bottom) {
                if !follow.following {
                    Button {
                        follow.returnToBottom()
                        toBottom()
                    } label: {
                        Label(follow.hasNew ? "有新内容" : "回到底部", systemImage: "arrow.down")
                            .font(.footnote.weight(.semibold))
                            .padding(.horizontal, 14)
                            .frame(minHeight: 36)
                            .background(.regularMaterial, in: Capsule())
                            .overlay { Capsule().strokeBorder(Color.primary.opacity(0.1)) }
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .padding(.bottom, 10)
                    .accessibilityLabel(follow.hasNew ? "有新内容，回到底部" : "回到底部")
                    .accessibilityIdentifier("chat-to-bottom")
                    .transition(.opacity.combined(with: .move(edge: .bottom)))
                }
            }
            .animation(.snappy, value: follow)
    }
}

/// 全屏对话在前台：连底部状态条一起藏（与终端页同一个计数）。
private struct ImmersiveScreen: ViewModifier {
    @Environment(HomeRouter.self) private var router: HomeRouter?

    func body(content: Content) -> some View {
        content
            .onAppear { router?.immersive += 1 }
            .onDisappear { if let router { router.immersive = max(0, router.immersive - 1) } }
    }
}

extension View {
    func immersiveScreen() -> some View { modifier(ImmersiveScreen()) }
}
