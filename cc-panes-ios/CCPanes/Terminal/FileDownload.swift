import Foundation

/// 从终端 / 对话的一行文字里认出电脑上的文件路径（Claude 常说「已生成 /Users/…/report.pdf」）。
/// 只认带扩展名的（目录不能下载）；相对路径按会话工作目录补全，`~/` 按工作目录推出的家目录展开。
enum FilePathDetector {
    private static let pathChars = #"[^\s'"`<>|;,()\[\]{}，。；：、（）「」『』“”‘’]"#
    private static let pattern = try! NSRegularExpression(
        pattern: "(?:~?/)?(?:\(pathChars)+/)+\(pathChars)+\\.[A-Za-z0-9]{1,8}(?![A-Za-z0-9/])")

    /// 最多返回 `limit` 个（去重，保持出现顺序）。
    static func paths(in text: String, cwd: String?, limit: Int = 3) -> [String] {
        let ns = text as NSString
        var out: [String] = []
        for match in pattern.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
            var raw = ns.substring(with: match.range)
            while let last = raw.last, ".:".contains(last) { raw.removeLast() }
            guard let resolved = resolve(raw, cwd: cwd), !out.contains(resolved) else { continue }
            out.append(resolved)
            if out.count == limit { break }
        }
        return out
    }

    static func resolve(_ raw: String, cwd: String?) -> String? {
        if raw.contains("://") { return nil }
        if raw.hasPrefix("/") { return raw }
        if raw.hasPrefix("~/") {
            guard let home = home(from: cwd) else { return nil }
            return home + raw.dropFirst(1)
        }
        // 网址片段（example.com/a.js）不算
        if raw.split(separator: "/").first?.contains(".") == true && !raw.hasPrefix(".") { return nil }
        guard let cwd, cwd.hasPrefix("/") else { return nil }
        let base = cwd.hasSuffix("/") ? String(cwd.dropLast()) : cwd
        let relative = raw.hasPrefix("./") ? String(raw.dropFirst(2)) : raw
        return base + "/" + relative
    }

    /// /Users/<name>/… → /Users/<name>
    static func home(from cwd: String?) -> String? {
        guard let cwd else { return nil }
        let parts = cwd.split(separator: "/", omittingEmptySubsequences: true)
        guard parts.count >= 2, parts[0] == "Users" || parts[0] == "home" else { return nil }
        return "/" + parts[0] + "/" + parts[1]
    }
}

extension APIClient {
    /// 下载电脑上的文件（≤10MB，电脑端 /api/fs/raw），存到手机临时目录，文件名保持原名。
    func downloadFile(_ path: String) async throws -> URL {
        var components = URLComponents(url: baseURL.appending(path: "/api/fs/raw"), resolvingAgainstBaseURL: false)!
        components.queryItems = [URLQueryItem(name: "path", value: path)]
        var request = URLRequest(url: components.url!)
        authorize(&request)
        request.timeoutInterval = 120
        let (data, response): (Data, URLResponse)
        do {
            (data, response) = try await URLSession.shared.data(for: request)
        } catch {
            throw APIError.network(error.localizedDescription)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            let message = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
            throw APIError.http(status, message?.isEmpty == false ? message! : "HTTP \(status)")
        }
        let folder = FileManager.default.temporaryDirectory.appending(path: "downloads/\(UUID().uuidString)",
                                                                      directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let name = (path as NSString).lastPathComponent
        let url = folder.appending(path: name.isEmpty ? "file" : name)
        try data.write(to: url)
        return url
    }
}
