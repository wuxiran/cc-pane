package com.ccpanes.chat.ui

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.Image
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ccpanes.chat.ChatImage
import com.ccpanes.chat.ComposerAttachment
import com.ccpanes.core.design.DK
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** 用户气泡里的图片行：右对齐缩略图，点开全屏放大；历史里省略了字节的显示占位（不崩、不空白）。 */
@Composable
fun ChatImageStrip(images: List<ChatImage>, modifier: Modifier = Modifier) {
    var viewing by remember { mutableStateOf<Int?>(null) }
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        images.forEachIndexed { index, image ->
            if (image.isOmitted) {
                OmittedImageTile()
            } else {
                ChatImageThumb(
                    image,
                    Modifier.clip(RoundedCornerShape(12.dp)).clickable(role = Role.Image, onClickLabel = "放大") { viewing = index }
                        .semantics { contentDescription = "图片 ${index + 1}，点按放大" },
                )
            }
        }
    }
    viewing?.let { index ->
        // 全屏只翻有字节的图：把原下标换算到过滤后的下标
        ChatImageViewer(
            images = images.filter { !it.isOmitted },
            start = images.take(index).count { !it.isOmitted },
            onDismiss = { viewing = null },
        )
    }
}

/** 按目标边长降采样解码（大图不整张进内存）。 */
internal fun decodeSampled(data: ByteArray, maxEdge: Int): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= maxEdge) sample *= 2
    return BitmapFactory.decodeByteArray(data, 0, data.size, BitmapFactory.Options().apply { inSampleSize = sample })
}

/** 缩略图：后台解码一次（大图不在重组里反复 decode）。 */
@Composable
fun ChatImageThumb(image: ChatImage, modifier: Modifier = Modifier, side: Dp = 96.dp) {
    val bitmap by produceState<Bitmap?>(null, image.contentKey) {
        val data = image.data ?: return@produceState
        value = withContext(Dispatchers.Default) { decodeSampled(data, maxEdge = 288) }
    }
    val shape = RoundedCornerShape(12.dp)
    Box(
        modifier.size(side).clip(shape).background(DK.inset).chatBorder(CT.border, 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        val current = bitmap
        if (current != null) {
            Image(current.asImageBitmap(), contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        } else {
            ChatSpinner(size = 16.dp)
        }
    }
}

/** 历史重放里被后端省略字节的图片（`historyImageDataOmitted`）。 */
@Composable
private fun OmittedImageTile() {
    Column(
        Modifier
            .size(96.dp)
            .background(DK.inset, RoundedCornerShape(12.dp))
            .padding(6.dp)
            .semantics(mergeDescendants = true) { contentDescription = "图片（历史记录未保存图片内容）" },
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    ) {
        Icon(Icons.Filled.Image, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(22.dp))
        Text("图片未保存在历史中", fontSize = 10.sp, lineHeight = 13.sp, color = CT.textTertiary, textAlign = TextAlign.Center)
    }
}

/** 全屏看图：左右翻页、双指缩放、双击切换放大。 */
@Composable
fun ChatImageViewer(images: List<ChatImage>, start: Int, onDismiss: () -> Unit) {
    if (images.isEmpty()) return
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            val pager = rememberPagerState(initialPage = start.coerceIn(0, images.lastIndex)) { images.size }
            HorizontalPager(pager, Modifier.fillMaxSize()) { page -> ZoomableImage(images[page]) }
            if (images.size > 1) {
                Text(
                    "${pager.currentPage + 1} / ${images.size}", color = Color.White.copy(alpha = 0.8f), fontSize = 13.sp,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 24.dp),
                )
            }
            Text(
                "完成", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .statusBarsPadding()
                    .padding(8.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
private fun ZoomableImage(image: ChatImage) {
    val bitmap by produceState<Bitmap?>(null, image.contentKey) {
        val data = image.data ?: return@produceState
        value = withContext(Dispatchers.Default) { decodeSampled(data, maxEdge = 4096) }
    }
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    val transform = rememberTransformableState { zoom, pan, _ ->
        scale = (scale * zoom).coerceIn(1f, 6f)
        offset = if (scale <= 1f) Offset.Zero else offset + pan
    }
    Box(
        Modifier
            .fillMaxSize()
            .pointerInput(Unit) {
                detectTapGestures(onDoubleTap = {
                    scale = if (scale > 1f) 1f else 2.5f
                    offset = Offset.Zero
                })
            }
            // 没放大时不吃单指拖动，留给翻页
            .transformable(transform, canPan = { scale > 1f }),
        contentAlignment = Alignment.Center,
    ) {
        val current = bitmap
        if (current != null) {
            Image(
                current.asImageBitmap(), contentDescription = "图片", contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize().graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    translationX = offset.x
                    translationY = offset.y
                },
            )
        } else {
            ChatSpinner(size = 24.dp, color = Color.White)
        }
    }
}

/**
 * 输入框上方待发送的附件（缩略图 + 逐张删除）。
 * @param removable 压缩发送中不允许移除（那一批已经交给编码器）。
 */
@Composable
fun ComposerAttachmentTray(
    attachments: List<ComposerAttachment>,
    modifier: Modifier = Modifier,
    removable: Boolean = true,
    onRemove: (String) -> Unit,
) {
    Row(
        modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (attachment in attachments) {
            androidx.compose.runtime.key(attachment.id) {
                Box(Modifier.padding(top = 6.dp, end = 6.dp)) {
                    Image(
                        remember(attachment.id) { attachment.thumbnail.asImageBitmap() }, contentDescription = "待发送的图片",
                        contentScale = ContentScale.Crop, modifier = Modifier.size(58.dp).clip(RoundedCornerShape(10.dp)),
                    )
                    Icon(
                        Icons.Filled.Cancel, contentDescription = "移除这张图片", tint = Color.White,
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .padding(0.dp)
                            .graphicsLayer {
                                translationX = 8.dp.toPx()
                                translationY = -8.dp.toPx()
                            }
                            .alpha(if (removable) 1f else 0.4f)
                            .size(24.dp)
                            .clip(CircleShape)
                            .background(Color.Black.copy(alpha = 0.6f), CircleShape)
                            .clickable(enabled = removable, role = Role.Button) { onRemove(attachment.id) },
                    )
                }
            }
        }
    }
}
