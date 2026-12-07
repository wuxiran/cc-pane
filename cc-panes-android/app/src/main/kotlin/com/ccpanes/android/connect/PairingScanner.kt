package com.ccpanes.android.connect

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import com.ccpanes.core.PairingQRPayload
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

/**
 * 扫描桌面端配对二维码（同 iOS PairingScannerSheet）。返回「开始扫码」函数：
 * 先要相机权限（被拒则说明并引导去系统设置），再打开 ZXing 取景页；扫到可解析的码回调 [onScanned]。
 */
@Composable
fun rememberPairingScanner(onScanned: (PairingQRPayload) -> Unit): () -> Unit {
    val context = LocalContext.current
    val latest by rememberUpdatedState(onScanned)
    var permissionDenied by remember { mutableStateOf(false) }

    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        val raw = result.contents ?: return@rememberLauncherForActivityResult // 用户取消
        val payload = PairingQRPayload.parse(raw)
        if (payload == null) {
            Toast.makeText(context, "这不是 CC-Panes 的配对二维码", Toast.LENGTH_SHORT).show()
        } else {
            latest(payload)
        }
    }
    val options = remember {
        ScanOptions()
            .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
            .setPrompt("对准电脑上「设置 → Web 访问 → 其他设备」里的二维码")
            .setBeepEnabled(false)
            .setOrientationLocked(false)
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) scan.launch(options) else permissionDenied = true
    }

    if (permissionDenied) {
        AlertDialog(
            onDismissRequest = { permissionDenied = false },
            title = { Text("没有相机权限") },
            text = { Text("在系统设置里允许 CC-Panes 使用相机后才能扫码；也可以返回手动填写地址和配对码。") },
            confirmButton = {
                TextButton(onClick = {
                    permissionDenied = false
                    context.startActivity(
                        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                    )
                }) { Text("打开设置") }
            },
            dismissButton = { TextButton(onClick = { permissionDenied = false }) { Text("取消") } },
        )
    }

    return {
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            scan.launch(options)
        } else {
            permission.launch(Manifest.permission.CAMERA)
        }
    }
}
