import SwiftUI
import UIKit

/// 全屏看图的一张图：原始字节（后台解码）或已解码的图。
enum ImagePreviewSource {
    case data(Data)
    case image(UIImage)
}

/// 点开缩略图时 `fullScreenCover(item:)` 用的起始页。
struct ImagePreviewItem: Identifiable {
    var index: Int
    var id: Int { index }
}

/// 全屏看图（对话气泡、对话输入框附件、终端输入栏附件共用）：
/// 左右翻页、双指缩放、双击切换放大；单击或下滑关闭。
struct ImagePreviewViewer: View {
    let sources: [ImagePreviewSource]
    @State private var page: Int
    @Environment(\.dismiss) private var dismiss

    init(sources: [ImagePreviewSource], start: Int = 0) {
        self.sources = sources
        _page = State(initialValue: min(max(0, start), max(0, sources.count - 1)))
    }

    var body: some View {
        NavigationStack {
            TabView(selection: $page) {
                ForEach(Array(sources.enumerated()), id: \.offset) { index, source in
                    ZoomableImage(source: source) { dismiss() }.tag(index)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: sources.count > 1 ? .automatic : .never))
            .background(Color.black.ignoresSafeArea())
            .navigationTitle(sources.count > 1 ? "\(page + 1) / \(sources.count)" : "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("完成") { dismiss() }
                }
            }
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbarColorScheme(.dark, for: .navigationBar)
        }
    }
}

private struct ZoomableImage: View {
    let source: ImagePreviewSource
    let onDismiss: () -> Void
    @State private var image: UIImage?
    @State private var scale: CGFloat = 1
    @State private var base: CGFloat = 1
    /// 未放大时往下拖的距离（超过阈值松手关闭）。
    @State private var drag: CGFloat = 0

    var body: some View {
        GeometryReader { proxy in
            ScrollView([.horizontal, .vertical], showsIndicators: false) {
                Group {
                    if let image {
                        Image(uiImage: image).resizable().scaledToFit()
                    } else {
                        ProgressView().tint(.white)
                    }
                }
                .frame(width: proxy.size.width * scale, height: proxy.size.height * scale)
            }
            .scrollDisabled(scale <= 1)
            .offset(y: drag)
            .opacity(1 - min(0.5, abs(drag) / 600))
            .gesture(MagnifyGesture()
                .onChanged { scale = min(6, max(1, base * $0.magnification)) }
                .onEnded { _ in base = scale })
            // 只认明显往下的拖动，不抢左右翻页
            .simultaneousGesture(DragGesture(minimumDistance: 24)
                .onChanged { value in
                    guard scale <= 1, value.translation.height > abs(value.translation.width) else { return }
                    drag = value.translation.height
                }
                .onEnded { value in
                    guard scale <= 1, drag > 0 else { return }
                    if drag > 120 || value.predictedEndTranslation.height > 300 {
                        onDismiss()
                    } else {
                        withAnimation(.snappy) { drag = 0 }
                    }
                })
            .onTapGesture(count: 2) {
                withAnimation(.snappy) { scale = scale > 1 ? 1 : 2.5 }
                base = scale
            }
            .onTapGesture { if scale <= 1 { onDismiss() } }
            .accessibilityAddTraits(.isImage)
            .accessibilityLabel("大图，单击或下滑关闭")
        }
        .task {
            switch source {
            case .image(let decoded):
                image = decoded
            case .data(let data):
                image = await Task.detached { UIImage(data: data) }.value
            }
        }
    }
}
