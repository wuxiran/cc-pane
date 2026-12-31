import UIKit

/// 「这个对话可能还在跑」：续接的入口有好几处（首页、工作空间、启动面板、iPad 侧栏），
/// 统一在最上层弹一次，不用每个页面各写一份。
@MainActor
enum ResumeQuestion {
    /// 返回要打开的终端；nil = 仍然续接；点「取消」抛 `CancellationError`（调用方不当错误提示）。弹不出来时抛错，不替用户决定。
    static func ask(_ candidates: [ResumePlan.Candidate]) async throws -> String? {
        let window = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .sorted { $0.activationState == .foregroundActive && $1.activationState != .foregroundActive }
            .compactMap(\.keyWindow).first
        guard var top = window?.rootViewController else {
            throw SessionResumeError("这个对话可能还在电脑上跑，请先到「会话」里看一眼。")
        }
        while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
        return try await withCheckedThrowingContinuation { continuation in
            let alert = UIAlertController(
                title: "这个对话可能还在跑",
                message: "同一个目录里有\(candidates.count > 1 ? "几个" : "一个")正在跑的终端，没记下对应哪个对话。"
                    + "如果就是它，再续接一份会让两边各聊各的。",
                preferredStyle: .alert)
            for candidate in candidates.prefix(4) {
                alert.addAction(UIAlertAction(title: openLabel(candidate), style: .default) { _ in
                    continuation.resume(returning: candidate.sessionId)
                })
            }
            alert.addAction(UIAlertAction(title: "仍然续接", style: .destructive) { _ in
                continuation.resume(returning: nil)
            })
            alert.addAction(UIAlertAction(title: "取消", style: .cancel) { _ in
                continuation.resume(throwing: CancellationError())
            })
            top.present(alert, animated: true)
        }
    }

    static func openLabel(_ candidate: ResumePlan.Candidate) -> String {
        guard let started = candidate.startedAt else { return "打开它" }
        return "打开它（\(started.formatted(.dateTime.month().day().hour().minute())) 启动）"
    }
}
