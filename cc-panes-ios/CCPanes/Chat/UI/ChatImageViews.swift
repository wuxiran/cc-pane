import SwiftUI
import UIKit

/// 用户气泡里的图片行：右对齐缩略图，点开全屏放大；历史里省略了字节的显示占位（不崩、不空白）。
struct ChatImageStrip: View {
    let images: [ChatImage]
    @State private var viewing: ViewerItem?

    var body: some View {
        HStack(spacing: 6) {
            ForEach(Array(images.enumerated()), id: \.offset) { index, image in
                if image.isOmitted {
                    OmittedImageTile(image: image)
                } else {
                    Button { viewing = ViewerItem(index: index) } label: { ChatImageThumb(image: image, side: 96) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("图片 \(index + 1)，点按放大")
                }
            }
        }
        .fullScreenCover(item: $viewing) { item in
            ChatImageViewer(images: images.filter { !$0.isOmitted }, start: viewerIndex(item.index))
        }
    }

    /// 全屏只翻有字节的图：把原下标换算到过滤后的下标。
    private func viewerIndex(_ index: Int) -> Int {
        images.prefix(index).filter { !$0.isOmitted }.count
    }

    struct ViewerItem: Identifiable {
        var index: Int
        var id: Int { index }
    }
}

/// 缩略图：后台解码一次（大图不在 body 里反复 decode）。
struct ChatImageThumb: View {
    let image: ChatImage
    var side: CGFloat = 96
    @State private var thumb: UIImage?

    var body: some View {
        ZStack {
            if let thumb {
                Image(uiImage: thumb).resizable().scaledToFill()
            } else {
                DK.inset
                ProgressView().controlSize(.small)
            }
        }
        .frame(width: side, height: side)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08)))
        .task(id: image.contentKey) {
            guard let data = image.data else { return }
            let target = CGSize(width: side * 3, height: side * 3)
            thumb = await Task.detached { UIImage(data: data)?.preparingThumbnail(of: target) }.value
        }
    }
}

/// 历史重放里被后端省略字节的图片（`historyImageDataOmitted`）。
private struct OmittedImageTile: View {
    let image: ChatImage

    var body: some View {
        VStack(spacing: 4) {
            Image(systemName: "photo").font(.title3)
            Text("图片未保存在历史中").font(.system(size: 10)).multilineTextAlignment(.center)
        }
        .foregroundStyle(.secondary)
        .padding(6)
        .frame(width: 96, height: 96)
        .background(DK.inset, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("图片（历史记录未保存图片内容）")
    }
}

/// 全屏看图：左右翻页、双指缩放、双击切换放大。
struct ChatImageViewer: View {
    let images: [ChatImage]
    @State var start: Int
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            TabView(selection: $start) {
                ForEach(Array(images.enumerated()), id: \.offset) { index, image in
                    ZoomableImage(data: image.data).tag(index)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: images.count > 1 ? .automatic : .never))
            .background(Color.black.ignoresSafeArea())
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
    let data: Data?
    @State private var image: UIImage?
    @State private var scale: CGFloat = 1
    @State private var base: CGFloat = 1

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
            .gesture(MagnifyGesture()
                .onChanged { scale = min(6, max(1, base * $0.magnification)) }
                .onEnded { _ in base = scale })
            .onTapGesture(count: 2) {
                withAnimation(.snappy) { scale = scale > 1 ? 1 : 2.5 }
                base = scale
            }
        }
        .task {
            guard let data else { return }
            image = await Task.detached { UIImage(data: data) }.value
        }
    }
}

/// 输入框上方待发送的附件（缩略图 + 逐张删除）。
struct ComposerAttachmentTray: View {
    let attachments: [ComposerAttachment]
    /// 压缩发送中不允许移除（那一批已经交给编码器）。
    var removable = true
    let onRemove: (UUID) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(attachments) { attachment in
                    Image(uiImage: attachment.thumbnail)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 58, height: 58)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(alignment: .topTrailing) {
                            Button { onRemove(attachment.id) } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.system(size: 18))
                                    .symbolRenderingMode(.palette)
                                    .foregroundStyle(.white, .black.opacity(0.6))
                            }
                            .buttonStyle(.plain)
                            .disabled(!removable)
                            .opacity(removable ? 1 : 0.4)
                            .offset(x: 6, y: -6)
                            .accessibilityLabel("移除这张图片")
                        }
                        .padding(.top, 6)
                        .padding(.trailing, 6)
                }
            }
            .padding(.horizontal, 4)
        }
    }
}

/// 一张待发送的图片：保留首级编码尺寸的解码图（长边 ≤2048、长截图按短边下限，发送时按预算再压）+ 托盘缩略图。
struct ComposerAttachment: Identifiable {
    let id = UUID()
    let image: UIImage
    let thumbnail: UIImage

    /// 从图片原始数据（PhotosPicker / 剪贴板 / 拖放，HEIC / PNG / JPEG）构建；不可解码返回 nil。
    static func make(data: Data) async -> ComposerAttachment? {
        await Task.detached {
            guard let source = UIImage(data: data) else { return nil }
            return make(image: source)
        }.value
    }

    static func make(image source: UIImage) -> ComposerAttachment? {
        let pixels = CGSize(width: source.size.width * source.scale, height: source.size.height * source.scale)
        guard pixels.width > 0, pixels.height > 0 else { return nil }
        // 与编码首级同一口径（长边 2048 + 短边下限）：长截图在这里就被压窄的话，后面再怎么编码也救不回来
        let target = ImageAttachmentEncoder.targetPixels(for: pixels, step: ImageAttachmentEncoder.ladder[0])
        let full = target.width < pixels.width
            ? source.preparingThumbnail(of: target) ?? source
            : source
        let thumbRatio = 180 / max(pixels.width, pixels.height)
        let thumb = source.preparingThumbnail(of: CGSize(width: pixels.width * thumbRatio, height: pixels.height * thumbRatio))
        return ComposerAttachment(image: full, thumbnail: thumb ?? full)
    }
}
