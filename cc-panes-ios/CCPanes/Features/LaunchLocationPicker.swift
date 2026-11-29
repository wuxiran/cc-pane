import SwiftUI

/// 启动位置选择（终端启动器与新建 Agent 对话共用）：默认 = 工作空间本身，可改到其下某个本地项目。
struct LaunchProjectPicker: View {
    let target: LaunchTarget
    /// 选中的项目 id（nil = 工作空间）。
    @Binding var projectId: String?

    var body: some View {
        Picker(selection: $projectId) {
            Label("工作空间（\(target.workspace.launchLabel)）", systemImage: "square.stack.3d.up").tag(String?.none)
            ForEach(target.localProjects) { project in
                Label(project.displayName, systemImage: "folder").tag(String?.some(project.id))
            }
        } label: {
            Label("启动位置", systemImage: "scope")
        }
        .pickerStyle(.menu)
    }
}

/// 落点说明：「工作空间 · ~/x」/「工作空间名 · ~/x/proj」。
func launchSubtitle(_ target: LaunchTarget) -> String {
    let path = target.request.map { abbreviatePath($0.cwd) } ?? "未设置路径"
    return target.project == nil ? "工作空间 · \(path)" : "\(target.workspace.launchLabel) · \(path)"
}
