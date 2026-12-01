package com.ccpanes.android.launch

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.design.DK

/**
 * 启动位置选择（终端启动器与新建 Agent 对话共用）：默认 = 工作空间本身，可改到其下某个本地项目。
 * 一行「启动位置 … 当前值 ⌄」，点按弹出菜单。
 *
 * @param projectId 选中的项目 id（null = 工作空间）。
 */
@Composable
fun LaunchProjectPicker(
    target: LaunchTarget,
    projectId: String?,
    onProjectIdChange: (String?) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    var open by remember { mutableStateOf(false) }
    val workspaceLabel = "工作空间（${target.workspace.launchLabel}）"
    val projects = target.localProjects
    val current = projects.firstOrNull { it.id == projectId }?.displayName ?: workspaceLabel
    val accent = MaterialTheme.colorScheme.primary
    Row(
        modifier.fillMaxWidth().clickable(enabled = enabled) { open = true }.padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.MyLocation, contentDescription = null, tint = accent, modifier = Modifier.size(20.dp))
        Text("启动位置", style = IosText.body)
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
            Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    current, color = DK.colors.secondary, style = IosText.body, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                Icon(Icons.Filled.UnfoldMore, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(16.dp))
            }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                DropdownMenuItem(
                    text = { Text(workspaceLabel) },
                    leadingIcon = { Icon(Icons.Filled.Layers, contentDescription = null) },
                    trailingIcon = { if (projectId == null) Icon(Icons.Filled.Check, contentDescription = "已选") },
                    onClick = {
                        open = false
                        onProjectIdChange(null)
                    },
                )
                for (project in projects) {
                    DropdownMenuItem(
                        text = { Text(project.displayName) },
                        leadingIcon = { Icon(Icons.Filled.Folder, contentDescription = null) },
                        trailingIcon = { if (projectId == project.id) Icon(Icons.Filled.Check, contentDescription = "已选") },
                        onClick = {
                            open = false
                            onProjectIdChange(project.id)
                        },
                    )
                }
            }
        }
    }
}

/** 落点说明：「工作空间 · ~/x」/「工作空间名 · ~/x/proj」。 */
fun launchSubtitle(target: LaunchTarget): String {
    val path = target.request?.let { abbreviatePath(it.cwd) } ?: "未设置路径"
    return if (target.project == null) "工作空间 · $path" else "${target.workspace.launchLabel} · $path"
}
