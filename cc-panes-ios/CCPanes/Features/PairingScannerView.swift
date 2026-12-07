import AVFoundation
import SwiftUI

/// 扫描桌面端配对二维码（AVFoundation，iPhone / iPad 通用）。识别到第一个可解析的码就回调并关闭。
struct PairingScannerSheet: View {
    var onScanned: (PairingQRPayload) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var access = AVCaptureDevice.authorizationStatus(for: .video)
    @State private var unrecognized = false

    var body: some View {
        NavigationStack {
            content
                .ignoresSafeArea(edges: .bottom)
                .navigationTitle("扫描配对二维码")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                }
        }
        .task {
            if access == .notDetermined {
                access = await AVCaptureDevice.requestAccess(for: .video) ? .authorized : .denied
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch access {
        case .authorized:
            ZStack(alignment: .bottom) {
                QRCameraView { raw in
                    guard let payload = PairingQRPayload.parse(raw) else {
                        unrecognized = true
                        return false
                    }
                    onScanned(payload)
                    dismiss()
                    return true
                }
                Text(unrecognized ? "这不是 CC-Panes 的配对二维码" : "对准电脑上「设置 → Web 访问 → 其他设备」里的二维码")
                    .font(.footnote)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding(.bottom, 48)
            }
            .background(Color.black)
        case .notDetermined:
            ProgressView()
        default:
            ContentUnavailableView {
                Label("没有相机权限", systemImage: "camera.badge.ellipsis")
            } description: {
                Text("在系统设置里允许 CC-Panes 使用相机后才能扫码；也可以返回手动填写地址和配对码。")
            } actions: {
                Button("打开设置") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                }
            }
        }
    }
}

/// 相机预览 + QR 识别。`onCode` 返回 true 表示已接受，停止继续识别。
private struct QRCameraView: UIViewControllerRepresentable {
    var onCode: (String) -> Bool

    func makeUIViewController(context: Context) -> QRCameraController {
        let controller = QRCameraController()
        controller.onCode = onCode
        return controller
    }

    func updateUIViewController(_ controller: QRCameraController, context: Context) {
        controller.onCode = onCode
    }
}

final class QRCameraController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Bool)?
    /// AVCaptureSession 不是 Sendable；只在 sessionQueue 上 start/stop，配置在 viewDidLoad 一次完成。
    private final class SessionBox: @unchecked Sendable { let session = AVCaptureSession() }
    private let box = SessionBox()
    private var session: AVCaptureSession { box.session }
    private let sessionQueue = DispatchQueue(label: "com.ccpanes.qr-scan")
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var accepted = false
    private var lastRejected: String?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return } // 模拟器无相机：保持黑屏
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let layer = AVCaptureVideoPreviewLayer(session: session)
        layer.videoGravity = .resizeAspectFill
        view.layer.addSublayer(layer)
        previewLayer = layer
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        let box = box
        sessionQueue.async { if !box.session.isRunning { box.session.startRunning() } }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        let box = box
        sessionQueue.async { if box.session.isRunning { box.session.stopRunning() } }
    }

    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let values = metadataObjects.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }
        MainActor.assumeIsolated { handle(values) } // delegate 队列设的是 .main
    }

    private func handle(_ values: [String]) {
        guard !accepted else { return }
        for value in values {
            guard value != lastRejected else { continue }
            if onCode?(value) == true {
                accepted = true
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                return
            }
            lastRejected = value
        }
    }
}
