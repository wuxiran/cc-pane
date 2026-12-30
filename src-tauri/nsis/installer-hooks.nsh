!macro CCPANES_SET_INSTALL_CONTEXT keepDaemon
  ; Treat both values as required. Never let a failed setter select a stale path
  ; or turn a session-preserving update into an uninstall.
  System::Call 'Kernel32::SetEnvironmentVariable(t, t) i("CCPANES_INSTALL_DIR", "$INSTDIR").r0'
  StrCmp $0 1 +2
  Abort "Cannot set the CC-Panes install directory."
  System::Call 'Kernel32::SetEnvironmentVariable(t, t) i("CCPANES_KEEP_DAEMON", "${keepDaemon}").r0'
  StrCmp $0 1 +2
  Abort "Cannot set the CC-Panes update mode."
!macroend

; 只清理本安装目录产生的数字后缀备份。跳过目录链接和仍被使用的文件。
; 卸载模板只删除打包时列出的资源，无法识别安装时才产生的备份。
!macro CCPANES_CLEAN_BINARY_BACKUPS
  ; Do not touch the daemon preserved by this update, even if its file is removable.
  nsExec::ExecToLog `powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "& { $$bin = Join-Path $$env:CCPANES_INSTALL_DIR 'binaries'; $$dir = Get-Item -LiteralPath $$bin -ErrorAction SilentlyContinue; if (-not $$dir -or ($$dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { exit 0 }; $$preserved = if ($$env:CCPANES_KEEP_DAEMON -eq '1') { 'cc-panes-daemon.exe' + $$env:CCPANES_OLD_SUFFIX }; Get-ChildItem -LiteralPath $$bin -File -Filter '*.old' -ErrorAction SilentlyContinue | Where-Object { $$PSItem.Name -ne $$preserved -and $$PSItem.Name -match '^cc-panes-(web|daemon)\.exe\.[0-9]+\.old$$' -and -not ($$PSItem.Attributes -band [IO.FileAttributes]::ReparsePoint) } | ForEach-Object { Remove-Item -LiteralPath $$PSItem.FullName -Force -ErrorAction SilentlyContinue }; exit 0 }"`
  Pop $0
!macroend

; 杀掉本安装目录下的进程（含微信组件 cc-wechat-mcp：它是 app 拉起的共享 MCP 子进程，
; 更新时 app 不带 /T 被杀，它会成孤儿继续锁住 exe）。`$$keepDaemon` = 1 时**放过 daemon**（更新路径专用）。
;
; 为什么更新时不能杀 daemon：PTY 会话的真身活在 daemon 里，且这里用的是
; `taskkill /F /T`——`/T` 杀整棵进程树，daemon 底下挂着的正是用户所有的 CLI 会话。
; 更新一次 = 所有在跑的 agent 全部当场消失。实测 0.11.7 更新后 18 个标签全灭
; （详见 docs/69 附注 与 docs/68 §2.5）。
;
; 卸载路径仍然全杀：那时用户就是要它们停。
!macro CCPANES_KILL_INSTALLED_PROCESSES
  ; Resolve exact executable paths under this install directory, then taskkill by PID.
  ; Update kills only each selected process: /T on the app would also kill its daemon child.
  ; Uninstall still terminates the selected process trees.
  nsExec::ExecToLog `powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "& { $$installDir = $$env:CCPANES_INSTALL_DIR; $$keep = $$env:CCPANES_KEEP_DAEMON -eq '1'; $$web = Join-Path $$installDir 'binaries\cc-panes-web.exe'; $$targets = @((Join-Path $$installDir 'cc-panes.exe'), $$web, (Join-Path $$installDir 'binaries\cc-wechat-mcp.exe'), (Join-Path $$installDir 'binaries\cc-memory-mcp.exe')); if ($$keep) { $$targets += ($$web + $$env:CCPANES_OLD_SUFFIX) } else { $$targets += (Join-Path $$installDir 'binaries\cc-panes-daemon.exe') }; Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object { $$targets -contains $$PSItem.ExecutablePath } | ForEach-Object { $$targetPid = $$PSItem.ProcessId; if ($$keep) { & taskkill.exe /F /PID $$targetPid 2>$$null | Out-Null } else { & taskkill.exe /F /T /PID $$targetPid 2>$$null | Out-Null } }; exit 0 }"`
  Pop $0
!macroend

; 移开 Web 的启动路径后再停 Web，避免存活的 daemon 趁安装间隙拉起旧版。
; 只改名 daemon，保留现有 PTY。两次改名都成功后才允许停止进程。
!macro CCPANES_RENAME_BINARIES_FOR_UPDATE
  StrCpy $1 ""
  System::Call 'Kernel32::GetTickCount64() l.r1'
  StrCmp $1 "" ccpanes_rename_failed
  StrCpy $1 ".$1.old"
  System::Call 'Kernel32::SetEnvironmentVariable(t, t) i("CCPANES_OLD_SUFFIX", "$1").r0'
  StrCmp $0 1 +2
  Abort "Cannot set the CC-Panes backup suffix."

  ; Never rename a directory or overwrite a backup from another run.
  IfFileExists "$INSTDIR\binaries\cc-panes-web.exe\*.*" ccpanes_rename_failed
  IfFileExists "$INSTDIR\binaries\cc-panes-daemon.exe\*.*" ccpanes_rename_failed
  IfFileExists "$INSTDIR\binaries\cc-panes-web.exe$1" ccpanes_rename_failed
  IfFileExists "$INSTDIR\binaries\cc-panes-daemon.exe$1" ccpanes_rename_failed
  StrCpy $2 0
  IfFileExists "$INSTDIR\binaries\cc-panes-web.exe" 0 ccpanes_rename_daemon
  ClearErrors
  Rename "$INSTDIR\binaries\cc-panes-web.exe" "$INSTDIR\binaries\cc-panes-web.exe$1"
  IfErrors ccpanes_rename_failed
  StrCpy $2 1

ccpanes_rename_daemon:
  IfFileExists "$INSTDIR\binaries\cc-panes-daemon.exe" 0 ccpanes_rename_done
  ClearErrors
  Rename "$INSTDIR\binaries\cc-panes-daemon.exe" "$INSTDIR\binaries\cc-panes-daemon.exe$1"
  IfErrors 0 ccpanes_rename_done
  ; Restore only the Web binary moved by this run. Never overwrite a new file.
  StrCmp $2 1 0 ccpanes_rename_failed
  IfFileExists "$INSTDIR\binaries\cc-panes-web.exe" ccpanes_rename_failed
  ClearErrors
  Rename "$INSTDIR\binaries\cc-panes-web.exe$1" "$INSTDIR\binaries\cc-panes-web.exe"
  IfErrors 0 ccpanes_rename_failed
  Abort "Could not restore cc-panes-web.exe from cc-panes-web.exe$1."

ccpanes_rename_failed:
  Abort "Cannot move the existing CC-Panes binaries. Update stopped before terminating processes."
ccpanes_rename_done:
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $0
  Push $1
  Push $2
  !insertmacro CCPANES_SET_INSTALL_CONTEXT 1
  !insertmacro CCPANES_RENAME_BINARIES_FOR_UPDATE
  !insertmacro CCPANES_KILL_INSTALLED_PROCESSES
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  ; Wait until all new binaries are in place before removing obsolete backups.
  !insertmacro CCPANES_CLEAN_BINARY_BACKUPS
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  ; Do not infer process identity from a wildcard backup name. Locked images may remain.
  !insertmacro CCPANES_SET_INSTALL_CONTEXT 0
  !insertmacro CCPANES_KILL_INSTALLED_PROCESSES
  !insertmacro CCPANES_CLEAN_BINARY_BACKUPS
  Pop $0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Run after a completed uninstall, including /S, but never during an update.
  ; Compare the full literal command written by background_startup.rs. Another
  ; installation may have registered the same per-user value since this install.
  ; Windows paths are case-insensitive ($INSTDIR casing can differ from the
  ; current_exe() spelling written at registration), so use StrCmp, not StrCmpS.
  StrCmp $UpdateMode 1 ccpanes_keep_user_data
  Push $0
  ClearErrors
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${BUNDLEID}.background"
  IfErrors ccpanes_login_checked
  StrCmp $0 '"$INSTDIR\${MAINBINARYNAME}.exe" --background-startup' 0 ccpanes_login_checked
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${BUNDLEID}.background"
  IfErrors 0 ccpanes_login_checked
  DetailPrint "Could not remove the CC-Panes login startup entry."
ccpanes_login_checked:
  ClearErrors
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${BUNDLEID}.desktop"
  IfErrors ccpanes_app_login_checked
  StrCmp $0 '"$INSTDIR\${MAINBINARYNAME}.exe" --login-launch' 0 ccpanes_app_login_checked
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${BUNDLEID}.desktop"
  IfErrors 0 ccpanes_app_login_checked
  DetailPrint "Could not remove the CC-Panes open-at-login entry."
ccpanes_app_login_checked:
  ClearErrors
  Pop $0

  ; Passive updater and /S uninstall paths must never delete user data.
  IfSilent ccpanes_keep_user_data 0
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "是否同时删除应用数据（设置、工作空间、会话历史）？此操作不可恢复。" IDNO ccpanes_keep_user_data

  RMDir /r "$APPDATA\com.ccpanes.app"
  RMDir /r "$LOCALAPPDATA\com.ccpanes.app"
  RMDir /r "$PROFILE\.cc-panes"

ccpanes_keep_user_data:
!macroend
