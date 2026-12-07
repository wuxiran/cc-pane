package com.ccpanes.android.transfer

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateMap
import com.ccpanes.core.APIClient
import com.ccpanes.core.CoreJson
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.Transfer
import com.ccpanes.core.TransferError
import com.ccpanes.core.TransferRules
import com.ccpanes.core.ackTransfer
import com.ccpanes.core.deleteTransfer
import com.ccpanes.core.downloadTransfer
import com.ccpanes.core.listTransfers
import com.ccpanes.core.uploadTransfer
import java.io.File
import java.io.InputStream
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer

/** 本机的一条传输记录（收到 / 发出），持久化在 [KeyValueStore]。 */
@Serializable
data class TransferRecord(
    /** 服务端 Transfer id；上传失败、还没拿到 id 的发出记录用本地 id（`local-…`）。 */
    val id: String,
    val computerId: String,
    val computerName: String,
    val direction: String,
    val fileName: String,
    val size: Long = 0,
    val mimeType: String? = null,
    val note: String? = null,
    val senderLabel: String? = null,
    val createdAt: Long,
    val state: State,
    /** 收到：本机文件的 content URI；发出：源文件 URI（只用于展示）。 */
    val uri: String? = null,
    /** 发出：电脑上的保存位置。 */
    val remotePath: String? = null,
    val error: String? = null,
    /** 收到的文件用户是否看过（传输页打开即算）。 */
    val seen: Boolean = true,
) {
    @Serializable
    enum class State { Downloading, Uploading, Done, Failed, Expired }

    val isReceived: Boolean get() = direction == Transfer.TO_PHONE
}

/** 一台可用的电脑（在线、已拿到客户端）。 */
data class TransferTarget(val computerId: String, val name: String, val api: APIClient)

/** 收到的文件落到哪里（Android：MediaStore 下载目录；单测：内存）。 */
interface TransferSink {
    /** 把下好的 `part` 存成 `folder/name`，返回可打开的 URI 字符串。 */
    fun save(part: File, folder: String, name: String, mimeType: String?): String

    fun delete(uri: String)
}

/** 收到新文件的系统通知（Android：NotificationManager；单测：记录）。 */
fun interface TransferAlert {
    fun received(record: TransferRecord)
}

/** 要上传的一个本机文件。 */
data class OutgoingFile(
    val name: String,
    val size: Long,
    val mimeType: String?,
    val uri: String?,
    val open: () -> InputStream,
)

/**
 * 传输的状态与流程（不碰 Android API，可单测）：拉列表 → 下载未收的 → 存盘 → ack → 通知；上传；记录增删。
 * 记录与进度都是 Compose 可观察状态。所有入口在主线程调用，网络 / 磁盘在 IO。
 */
class TransferEngine(
    private val prefs: KeyValueStore,
    private val cacheDir: File,
    private val sink: TransferSink,
    private val alert: TransferAlert,
    private val now: () -> Long = System::currentTimeMillis,
) {
    var records by mutableStateOf(load())
        private set

    /** id → 0..1（总大小未知时为 -1）。 */
    val progress: SnapshotStateMap<String, Float> = mutableStateMapOf()

    /** 不支持传输（电脑端版本太旧）的电脑 id。 */
    var unsupported by mutableStateOf<Set<String>>(emptySet())
        private set

    /** 有新收到的、还没在传输页看过的文件。 */
    val unseen: Int get() = records.count { it.isReceived && !it.seen && it.state == TransferRecord.State.Done }

    private val pollLock = Mutex()

    // region 记录

    private fun load(): List<TransferRecord> = prefs.string(KEY)?.let {
        runCatching { CoreJson.decodeFromString(ListSerializer(TransferRecord.serializer()), it) }.getOrNull()
    } ?: emptyList()

    private fun save() {
        prefs.set(KEY, CoreJson.encodeToString(ListSerializer(TransferRecord.serializer()), records))
    }

    private fun upsert(record: TransferRecord, replacing: String = record.id) {
        val rest = records.filterNot { it.id == replacing || it.id == record.id }
        records = (listOf(record) + rest).sortedByDescending { it.createdAt }.take(MAX_RECORDS)
        save()
    }

    private fun update(id: String, change: (TransferRecord) -> TransferRecord) {
        val current = records.firstOrNull { it.id == id } ?: return
        upsert(change(current))
    }

    fun markSeen() {
        if (records.none { !it.seen }) return
        records = records.map { if (it.seen) it else it.copy(seen = true) }
        save()
    }

    /** 删记录；收到的连本机文件一起删，发出的顺带撤回电脑上的记录（不删电脑上的文件）。 */
    suspend fun remove(record: TransferRecord, api: APIClient?) {
        records = records.filterNot { it.id == record.id }
        save()
        progress.remove(record.id)
        if (record.isReceived) {
            record.uri?.let { uri -> withContext(Dispatchers.IO) { runCatching { sink.delete(uri) } } }
            File(cacheDir, "${record.id}.part").delete()
        } else if (api != null && !record.id.startsWith(LOCAL_PREFIX)) {
            runCatching { api.deleteTransfer(record.id) }
        }
    }

    // endregion

    // region 接收

    /** 本机已经处理完（不必再下）的 id：已收完的、已过期的。 */
    private fun finishedIds(): Set<String> = records
        .filter { it.isReceived && (it.state == TransferRecord.State.Done || it.state == TransferRecord.State.Expired) }
        .mapTo(mutableSetOf()) { it.id }

    /** 拉每台电脑的列表并下载新文件。同时只跑一轮（前台循环 / 后台任务 / 推送并发触发时排队）。返回新收到的个数。 */
    suspend fun poll(targets: List<TransferTarget>): Int = pollLock.withLock {
        var received = 0
        for (target in targets) {
            val list = try {
                target.api.listTransfers()
            } catch (e: CancellationException) {
                throw e
            } catch (_: TransferError.Unsupported) {
                unsupported = unsupported + target.computerId
                continue
            } catch (_: Exception) {
                continue // 离线 / 超时：下一轮再试
            }
            unsupported = unsupported - target.computerId
            for (transfer in TransferRules.pending(list, finishedIds(), now())) {
                if (download(target, transfer)) received += 1
            }
        }
        received
    }

    private suspend fun download(target: TransferTarget, transfer: Transfer): Boolean {
        val base = TransferRecord(
            id = transfer.id, computerId = target.computerId, computerName = target.name,
            direction = Transfer.TO_PHONE, fileName = TransferRules.safeFileName(transfer.fileName), size = transfer.size,
            mimeType = transfer.mimeType, note = transfer.note, senderLabel = transfer.senderLabel,
            createdAt = transfer.createdAt.takeIf { it > 0 } ?: now(), state = TransferRecord.State.Downloading, seen = true,
        )
        upsert(base)
        val part = File(cacheDir, "${transfer.id}.part").apply { parentFile?.mkdirs() }
        return try {
            target.api.downloadTransfer(transfer.id, part, progressReporter(transfer.id))
            val uri = withContext(Dispatchers.IO) {
                sink.save(part, TransferRules.folderName(target.name), base.fileName, transfer.mimeType)
            }
            part.delete()
            val done = base.copy(state = TransferRecord.State.Done, uri = uri, size = maxOf(base.size, 0), seen = false)
            upsert(done)
            runCatching { target.api.ackTransfer(transfer.id) }
            alert.received(done)
            true
        } catch (e: CancellationException) {
            throw e
        } catch (_: TransferError.Gone) {
            part.delete()
            upsert(base.copy(state = TransferRecord.State.Expired, error = TransferError.Gone().message))
            false
        } catch (e: Exception) {
            // 网络断了：保留 .part，下一轮 Range 续传
            upsert(base.copy(state = TransferRecord.State.Failed, error = e.message))
            false
        } finally {
            progress.remove(transfer.id)
        }
    }

    // endregion

    /** 进度回调（IO 线程，每 64KB 一次）→ 只在变化 ≥1% 时写 Compose 状态。 */
    private fun progressReporter(id: String): (Long, Long) -> Unit {
        var last = -2f
        return { done, total ->
            val value = if (total > 0) done.toFloat() / total else -1f
            if (value < 0f && last != -1f || value - last >= 0.01f || value >= 1f) {
                last = value
                progress[id] = value
            }
        }
    }

    // region 发送

    /** 依次上传到一台电脑；返回失败个数。 */
    suspend fun send(target: TransferTarget, files: List<OutgoingFile>): Int {
        var failed = 0
        for (file in files) {
            val localId = LOCAL_PREFIX + UUID.randomUUID()
            val base = TransferRecord(
                id = localId, computerId = target.computerId, computerName = target.name,
                direction = Transfer.TO_COMPUTER, fileName = file.name, size = file.size, mimeType = file.mimeType,
                createdAt = now(), state = TransferRecord.State.Uploading, uri = file.uri,
            )
            upsert(base)
            try {
                val saved = target.api.uploadTransfer(file.name, file.size, file.mimeType, file.open, onProgress = progressReporter(localId))
                upsert(
                    base.copy(id = saved.id, state = TransferRecord.State.Done, remotePath = saved.path, size = saved.size.takeIf { it > 0 } ?: file.size),
                    replacing = localId,
                )
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (e is TransferError.Unsupported) unsupported = unsupported + target.computerId
                upsert(base.copy(state = TransferRecord.State.Failed, error = e.message))
                failed += 1
            } finally {
                progress.remove(localId)
            }
        }
        return failed
    }

    // endregion

    companion object {
        const val KEY = "ccpanes.transfers"
        const val MAX_RECORDS = 300
        const val LOCAL_PREFIX = "local-"
    }
}
