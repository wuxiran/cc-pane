package com.ccpanes.android.transfer

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ActivityNotFoundException
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import android.widget.Toast
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import com.ccpanes.android.CCPanesApplication
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.MainActivity
import com.ccpanes.android.R
import com.ccpanes.core.APIClient
import com.ccpanes.core.AddressProbe
import com.ccpanes.core.ComputerBookStore
import com.ccpanes.core.ComputerNaming
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.TokenVault
import com.ccpanes.core.TransferRules
import java.io.File
import java.util.concurrent.TimeUnit
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * 文件传输的 Android 外壳（进程级，[com.ccpanes.android.AppContainer] 持有）：
 * MediaStore 落盘、系统通知、前台 15s 轮询、WorkManager 后台检查、把 content URI 变成待上传文件。
 */
class TransferCenter(
    private val app: Context,
    prefs: KeyValueStore,
    private val computers: ComputerBookStore,
    private val vault: TokenVault,
) {
    val engine = TransferEngine(
        prefs = prefs,
        cacheDir = File(app.cacheDir, "transfers"),
        sink = MediaStoreSink(app),
        alert = TransferAlert(::notifyReceived),
    )

    private val wake = Channel<Unit>(Channel.CONFLATED)

    /** 立即拉一轮（回前台、进传输页、下拉刷新）。 */
    fun pollSoon() {
        wake.trySend(Unit)
    }

    /** 首页存活期间常驻：App 在前台时每 15s 拉一轮在线电脑；回前台立刻拉。 */
    suspend fun runForeground(hub: ConnectionHub) {
        val lifecycle = ProcessLifecycleOwner.get().lifecycle
        while (true) {
            lifecycle.currentStateFlow.first { it.isAtLeast(Lifecycle.State.STARTED) }
            engine.poll(onlineTargets(hub))
            withTimeoutOrNull(FOREGROUND_INTERVAL) { wake.receive() }
        }
    }

    fun onlineTargets(hub: ConnectionHub): List<TransferTarget> = hub.links.mapNotNull { link ->
        val api = link.api?.takeIf { link.status.isOnline } ?: return@mapNotNull null
        TransferTarget(link.id, hub.name(link.id), api)
    }

    /** 后台一轮（WorkManager）：拉所有能连上的电脑。 */
    suspend fun backgroundPass(hub: ConnectionHub?): Int {
        val targets = availableTargets(hub)
        // 记录 / 进度是 Compose 状态：轮询在主线程跑（网络与磁盘内部各自切 IO）
        return withContext(Dispatchers.Main.immediate) { engine.poll(targets) }
    }

    /**
     * 能用的电脑：进程里有在线的首页会话就用它的连接；否则按地址簿自己连
     * （只连已配对、开着「保持连接」的电脑；后台任务和分享入口用）。
     */
    suspend fun availableTargets(hub: ConnectionHub?): List<TransferTarget> {
        val live = withContext(Dispatchers.Main.immediate) { hub?.let(::onlineTargets).orEmpty() }
        if (live.isNotEmpty()) return live
        val book = computers.load().computers.filter { it.isEnabled && it.isPaired }
        val names = ComputerNaming.displayNames(book)
        return coroutineScope {
            book.map { computer ->
                async {
                    val token = computer.tokenAccount?.let(vault::token) ?: return@async null
                    val url = AddressProbe.pickBest(computer.addresses) ?: return@async null
                    TransferTarget(computer.id, names[computer.id] ?: computer.name, APIClient(baseURL = url, token = token))
                }
            }.awaitAll().filterNotNull()
        }
    }

    // region 本机文件

    /** content URI → 待上传文件（名字 / 大小从 ContentResolver 查；流在上传时才打开）。 */
    fun outgoing(uri: Uri): OutgoingFile {
        val resolver = app.contentResolver
        var name: String? = null
        var size = -1L
        runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    name = cursor.getString(0)
                    if (!cursor.isNull(1)) size = cursor.getLong(1)
                }
            }
        }
        val mime = resolver.getType(uri)
        val fallback = "share-${System.currentTimeMillis()}" +
            (MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)?.let { ".$it" } ?: "")
        return OutgoingFile(
            name = TransferRules.safeFileName(name ?: uri.lastPathSegment ?: fallback),
            size = size, mimeType = mime, uri = uri.toString(),
            open = { resolver.openInputStream(uri) ?: error("无法读取文件") },
        )
    }

    /** 分享过来的纯文本：存成 .txt 再上传。 */
    fun outgoingText(text: String): OutgoingFile {
        val file = File(app.cacheDir, "share-${System.currentTimeMillis()}.txt").apply { writeText(text) }
        return OutgoingFile(file.name, file.length(), "text/plain", null) { file.inputStream() }
    }

    fun open(context: Context, record: TransferRecord) {
        val uri = record.uri?.let(Uri::parse) ?: return
        val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, record.mimeType ?: app.contentResolver.getType(uri) ?: "*/*")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try {
            context.startActivity(Intent.createChooser(intent, record.fileName))
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(context, "没有能打开这个文件的应用", Toast.LENGTH_SHORT).show()
        }
    }

    fun share(context: Context, record: TransferRecord) {
        val uri = record.uri?.let(Uri::parse) ?: return
        val intent = Intent(Intent.ACTION_SEND).setType(record.mimeType ?: "*/*")
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        context.startActivity(Intent.createChooser(intent, record.fileName))
    }

    // endregion

    // region 通知

    private fun notifyReceived(record: TransferRecord) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(app, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        val manager = app.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "收到的文件", NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = "电脑发到手机的文件下载完成时提醒"
            },
        )
        val open = Intent(app, MainActivity::class.java)
            .putExtra(MainActivity.EXTRA_OPEN_TRANSFERS, true)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val pending = PendingIntent.getActivity(
            app, record.id.hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val body = buildString {
            append(record.fileName)
            if (record.size > 0) append(" · ").append(TransferRules.humanSize(record.size))
            record.note?.takeIf { it.isNotBlank() }?.let { append('\n').append(it) }
        }
        val notification = NotificationCompat.Builder(app, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_transfer_notification)
            .setContentTitle("${record.computerName} 发来文件")
            .setContentText(body.lineSequence().first())
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(pending)
            .setAutoCancel(true)
            .build()
        manager.notify(record.id.hashCode(), notification)
    }

    // endregion

    companion object {
        const val CHANNEL_ID = "transfers"
        val FOREGROUND_INTERVAL = 15.seconds
        private const val WORK_NAME = "ccpanes-transfer-check"

        /** 登记后台定期检查（系统最小间隔 15 分钟，联网时才跑）。重复调用保持已有计划。 */
        fun schedule(context: Context) {
            val request = PeriodicWorkRequestBuilder<TransferWorker>(15, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            WorkManager.getInstance(context).enqueueUniquePeriodicWork(WORK_NAME, ExistingPeriodicWorkPolicy.KEEP, request)
        }
    }
}

/** 后台定期检查电脑发来的文件。 */
class TransferWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val container = (applicationContext as CCPanesApplication).container
        return try {
            container.transfers.backgroundPass(container.session?.hub)
            Result.success()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            Result.retry()
        }
    }
}

/** 收到的文件存进「下载/CC-Panes/<电脑名>/」（MediaStore，不需要存储权限）。 */
private class MediaStoreSink(private val context: Context) : TransferSink {
    override fun save(part: File, folder: String, name: String, mimeType: String?): String {
        val resolver = context.contentResolver
        val relative = "${Environment.DIRECTORY_DOWNLOADS}/CC-Panes/$folder/"
        val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val existing = mutableSetOf<String>()
        resolver.query(
            collection, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME),
            "${MediaStore.MediaColumns.RELATIVE_PATH} = ?", arrayOf(relative), null,
        )?.use { cursor -> while (cursor.moveToNext()) cursor.getString(0)?.let(existing::add) }
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, TransferRules.uniqueName(name, existing))
            put(MediaStore.MediaColumns.MIME_TYPE, mimeType ?: guessMime(name))
            put(MediaStore.MediaColumns.RELATIVE_PATH, relative)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(collection, values) ?: error("无法写入下载目录")
        try {
            resolver.openOutputStream(uri)?.use { out -> part.inputStream().use { it.copyTo(out, 64 * 1024) } }
                ?: error("无法写入下载目录")
            resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
            resolver.delete(uri, null, null)
            throw e
        }
        return uri.toString()
    }

    override fun delete(uri: String) {
        context.contentResolver.delete(Uri.parse(uri), null, null)
    }

    private fun guessMime(name: String): String =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
}
