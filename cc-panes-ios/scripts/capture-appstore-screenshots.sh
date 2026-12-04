#!/usr/bin/env bash
# App Store 截图（6.9"，1320×2868）：在演示模式下按启动参数直达各页面，用 simctl 截屏。
#
#   scripts/capture-appstore-screenshots.sh [模拟器 UDID] [输出目录]
#
# - 模拟器默认找名为「iPhone 17 Pro Max」的可用设备；建议用一台专用的（截图前会卸载重装 App，清掉本地状态）。
# - 需要先构建 Debug 版：xcodebuild … -scheme CCPanes -destination 'platform=iOS Simulator,id=<UDID>'
#   -derivedDataPath <dd> build；用 APP=<…/CCPanes.app> 指定产物路径。
# - 界面只有简体中文，截图即 zh-Hans。
set -euo pipefail

XCRUN=/usr/bin/xcrun
HERE="$(cd "$(dirname "$0")/.." && pwd)"
UDID="${1:-$($XCRUN simctl list devices available | grep -m1 'iPhone 17 Pro Max' | grep -oE '[0-9A-F-]{36}')}"
OUT="${2:-$HERE/AppStore/screenshots/6.9}"
APP="${APP:?用 APP=<路径/CCPanes.app> 指定 Debug 模拟器产物}"
BUNDLE=com.ccpanes.ios

mkdir -p "$OUT"
$XCRUN simctl boot "$UDID" 2>/dev/null || true
$XCRUN simctl bootstatus "$UDID" -b >/dev/null
$XCRUN simctl status_bar "$UDID" override --time 9:41 --batteryState charged --batteryLevel 100 \
  --wifiBars 3 --cellularBars 4 --dataNetwork wifi
$XCRUN simctl uninstall "$UDID" "$BUNDLE" 2>/dev/null || true
$XCRUN simctl install "$UDID" "$APP"

shot() { # 文件名 等待秒数 启动参数…
  local name="$1" wait="$2"; shift 2
  $XCRUN simctl launch --terminate-running-process "$UDID" "$BUNDLE" -demoMode YES -appearance dark "$@" >/dev/null
  sleep "$wait"
  $XCRUN simctl io "$UDID" screenshot --type=png "$OUT/$name.png" >/dev/null 2>&1
  echo "$OUT/$name.png"
}

shot 01-workspace-continue 8 -initialTab workspace
shot 02-terminal-orchestration 10 -initialTab terminal
shot 03-reflow-terminal 9 -openSession d-api -openSessionTitle "api-server (Claude)"
shot 04-permission-keybar 9 -openSession d-ios -openSessionTitle "ios-app (Claude)"
shot 05-agent-chat 14 -openChat demo-chat
shot 06-settings-notifications 7 -initialTab settings

$XCRUN simctl status_bar "$UDID" clear
