#!/usr/bin/env bash
# 「点通知打开会话」UI 测试的远程推送模式（见 CCPanesUITests/NotificationTapUITests.swift）：
# 盯着 <目录>/push-request，出现就用 `xcrun simctl push` 往模拟器投一条与电脑端 APNs（build_payload）同形的推送，
# 投完删掉请求文件。配合：
#   TEST_RUNNER_PUSH_DIR=<目录> xcodebuild test -scheme CCPanesUIShots \
#     -destination 'platform=iOS Simulator,id=<udid>' -only-testing:CCPanesUITests/NotificationTapUITests
# 用法：scripts/notification-tap-push.sh <模拟器 udid> <目录>
set -euo pipefail
udid="$1"
dir="$2"
mkdir -p "$dir"
while true; do
  if [[ -f "$dir/push-request" ]]; then
    session="$(cat "$dir/push-request")"
    payload="$dir/payload.apns"
    cat > "$payload" <<JSON
{"aps":{"alert":{"title":"ios-app (Claude)","body":"需要你输入"},"sound":"default","thread-id":"$session"},
 "sessionId":"$session","kind":"waiting","computerInstanceId":"demo-instance"}
JSON
    /usr/bin/xcrun simctl push "$udid" com.ccpanes.ios "$payload"
    rm -f "$dir/push-request"
  fi
  sleep 0.3
done
