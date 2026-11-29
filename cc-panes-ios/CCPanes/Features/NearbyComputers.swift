import SwiftUI
import UIKit

/// 「附近的电脑」：浏览局域网 `_ccpanes._tcp`，点一项把 `http://IP:端口` 填进地址框。
/// 只在本节可见时浏览（离开页面即停），找不到 / 权限被拒时仍可手填。
struct NearbyComputersSection: View {
    var onPick: (String) -> Void
    @State private var browser = LanBrowser()

    var body: some View {
        Section {
            ForEach(browser.computers) { computer in
                Button {
                    if let address = computer.address { onPick(address) }
                } label: {
                    NearbyRow(computer: computer)
                }
                .tint(.primary)
                .disabled(computer.address == nil)
            }
            statusRow
        } header: {
            Text("附近的电脑")
        } footer: {
            Text("电脑端需开启「Web 访问 → 允许其他设备连接」才会出现在这里。点一台自动填入地址，再输入配对码。")
        }
        .onAppear { browser.start() }
        .onDisappear { browser.stop() }
    }

    @ViewBuilder private var statusRow: some View {
        switch browser.status {
        case .denied:
            Label("没有本地网络权限：到「设置 → 隐私与安全性 → 本地网络」打开 CC-Panes，或直接手填地址",
                  systemImage: "wifi.exclamationmark")
                .font(.footnote).foregroundStyle(.orange)
        case .failed(let message):
            Label("搜索失败：\(message)（可直接手填地址）", systemImage: "exclamationmark.triangle")
                .font(.footnote).foregroundStyle(.secondary)
        case .searching where browser.computers.isEmpty:
            HStack(spacing: 8) {
                ProgressView()
                Text("正在搜索局域网…").font(.footnote).foregroundStyle(.secondary)
            }
        default:
            EmptyView()
        }
    }
}

private struct NearbyRow: View {
    let computer: NearbyComputer

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "desktopcomputer").foregroundStyle(.tint)
            VStack(alignment: .leading, spacing: 2) {
                Text(computer.name).lineLimit(1)
                Text(verbatim: computer.host.map { "\($0):\(String(computer.port))" }
                     ?? (computer.resolveFailed ? "拿不到局域网地址，请手填" : "正在解析地址…"))
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if computer.resolveFailed {
                Image(systemName: "exclamationmark.circle").foregroundStyle(.secondary)
            } else if computer.address == nil {
                ProgressView()
            } else {
                Image(systemName: "arrow.up.left").font(.caption).foregroundStyle(.secondary)
            }
        }
        .contentShape(Rectangle())
    }
}

/// 地址输入框：直接用 UITextField。
///
/// 只在文本确实不同才回写 `text`，编辑中的选区 / 光标不会被 SwiftUI 的重绘重置；
/// 点按定位、长按放大镜拖动、空格键触控板都是系统原生行为。自带一键清除（编辑时显示）。
struct AddressTextField: UIViewRepresentable {
    var placeholder: String
    @Binding var text: String
    var onSubmit: () -> Void = {}

    func makeUIView(context: Context) -> UITextField {
        let field = UITextField()
        field.placeholder = placeholder
        field.text = text
        field.keyboardType = .URL
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.spellCheckingType = .no
        field.smartDashesType = .no
        field.smartQuotesType = .no
        field.textContentType = .URL
        field.returnKeyType = .go
        field.clearButtonMode = .whileEditing
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.delegate = context.coordinator
        field.addTarget(context.coordinator, action: #selector(Coordinator.changed(_:)), for: .editingChanged)
        return field
    }

    func updateUIView(_ field: UITextField, context: Context) {
        context.coordinator.parent = self
        if field.text != text { field.text = text }
        field.placeholder = placeholder
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextField, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? uiView.intrinsicContentSize.width, height: uiView.intrinsicContentSize.height)
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    @MainActor final class Coordinator: NSObject, UITextFieldDelegate {
        var parent: AddressTextField
        init(parent: AddressTextField) { self.parent = parent }

        @objc func changed(_ field: UITextField) {
            let value = field.text ?? ""
            if parent.text != value { parent.text = value }
        }

        func textFieldShouldClear(_ textField: UITextField) -> Bool {
            parent.text = ""
            return true
        }

        func textFieldShouldReturn(_ textField: UITextField) -> Bool {
            textField.resignFirstResponder()
            parent.onSubmit()
            return true
        }
    }
}
