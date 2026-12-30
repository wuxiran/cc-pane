import Foundation

extension APIClient {
    /// 登记一条启动记录（best-effort：失败时服务端建会话也会兜底补行）。
    /// 有了这一行，服务端建会话时把 PTY 绑上去，之后捕获的 resume id 才有地方落库——
    /// iOS 新建的会话在电脑端「启动历史」里可见、可恢复，与桌面端新建的同口径。
    func addLaunchRecord(launchId: String, projectPath: String, workspaceName: String?,
                         cliTool: CliTool, launchProfileId: String? = nil) async {
        struct Body: Encodable {
            let projectId: String; let projectName: String; let projectPath: String
            let cliTool: String; let workspaceName: String?
            let launchProfileId: String?
        }
        let body = Body(projectId: launchId, projectName: pathBasename(projectPath), projectPath: projectPath,
                        cliTool: cliTool.rawValue, workspaceName: workspaceName,
                        launchProfileId: launchProfileId)
        let _: IgnoredResponse? = try? await send("POST", "/api/launch-history", body: body)
    }
}

/// 204 / 任意响应体都忽略。
private struct IgnoredResponse: Decodable {
    init(from decoder: Decoder) throws {}
}
