#!/usr/bin/env bash
# 归档 iPhone App（scheme CCPanes）并按 App Store Connect 方式导出 / 上传。
#
#   TEAM=<Team ID> scripts/archive-appstore.sh
#
# 环境变量：
#   TEAM            必填。开发者团队 ID（不写进仓库，project.yml 里 DEVELOPMENT_TEAM 保持为空）
#   DESTINATION     export（默认，只在本地导出 .ipa）| upload（导出后直接传到 App Store Connect）
#   BUILD_NUMBER    构建号（CFBundleVersion），默认按时间 yyyyMMddHHmm，保证单调递增
#   OUT             输出目录，默认 cc-panes-ios/build/appstore
#   EXPORT_PROFILE  可选：App Store 描述文件名。给了就用手动签名导出（Apple Distribution + 该描述文件），
#                   不依赖 Xcode 里登录的账号（无账号时自动导出会报 "No Accounts"）；证书需已在钥匙串里且已解锁。
#   ASC_KEY_PATH / ASC_KEY_ID / ASC_ISSUER_ID
#                   可选：App Store Connect API 密钥（.p8 路径 / Key ID / Issuer ID）。给了就用它做云签名与上传
#                   （-authenticationKey*），不依赖 Xcode 里登录的账号；三项要么都给要么都不给。
#
# 签名：自动签名 + -allowProvisioningUpdates，Xcode 会按需创建 Apple Distribution 证书与 App Store 描述文件。
# 版本号（MARKETING_VERSION）在 project.yml 里维护。
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"
TEAM="${TEAM:?设置 TEAM=<开发者 Team ID>}"
DESTINATION="${DESTINATION:-export}"
BUILD_NUMBER="${BUILD_NUMBER:-$(date +%Y%m%d%H%M)}"
OUT="${OUT:-$HERE/build/appstore}"
XCODEBUILD=(/usr/bin/xcrun xcodebuild)

case "$DESTINATION" in export|upload) ;; *) echo "DESTINATION 只能是 export 或 upload" >&2; exit 2 ;; esac

AUTH=()
if [[ -n "${ASC_KEY_PATH:-}${ASC_KEY_ID:-}${ASC_ISSUER_ID:-}" ]]; then
  : "${ASC_KEY_PATH:?ASC_KEY_PATH / ASC_KEY_ID / ASC_ISSUER_ID 需要一起给}"
  : "${ASC_KEY_ID:?ASC_KEY_PATH / ASC_KEY_ID / ASC_ISSUER_ID 需要一起给}"
  : "${ASC_ISSUER_ID:?ASC_KEY_PATH / ASC_KEY_ID / ASC_ISSUER_ID 需要一起给}"
  KEY_PATH="${ASC_KEY_PATH/#\~/$HOME}"
  [[ -f "$KEY_PATH" ]] || { echo "找不到 API 密钥文件：$KEY_PATH" >&2; exit 2; }
  AUTH=(-authenticationKeyPath "$KEY_PATH" -authenticationKeyID "$ASC_KEY_ID" -authenticationKeyIssuerID "$ASC_ISSUER_ID")
fi

ARCHIVE="$OUT/CCPanes.xcarchive"
EXPORT="$OUT/export"
OPTIONS="$OUT/ExportOptions.plist"
mkdir -p "$OUT"
rm -rf "$ARCHIVE" "$EXPORT"

cd "$HERE"
command -v xcodegen >/dev/null && xcodegen generate --quiet

echo "==> 归档 CCPanes（构建号 ${BUILD_NUMBER}）"
nice -n 19 "${XCODEBUILD[@]}" archive \
  -project CCPanes.xcodeproj -scheme CCPanes -configuration Release \
  -destination 'generic/platform=iOS' \
  -archivePath "$ARCHIVE" -derivedDataPath "$OUT/DerivedData" \
  -allowProvisioningUpdates ${AUTH[@]+"${AUTH[@]}"} \
  -skipPackagePluginValidation -skipMacroValidation \
  DEVELOPMENT_TEAM="$TEAM" CODE_SIGN_STYLE=Automatic CURRENT_PROJECT_VERSION="$BUILD_NUMBER"

# ExportOptions：App Store Connect 分发；默认自动签名，给了 EXPORT_PROFILE 则手动签名。团队 ID 来自环境变量（不入库）
if [[ -n "${EXPORT_PROFILE:-}" ]]; then
  SIGNING_XML="	<key>signingStyle</key>
	<string>manual</string>
	<key>signingCertificate</key>
	<string>Apple Distribution</string>
	<key>provisioningProfiles</key>
	<dict>
		<key>com.ccpanes.ios</key>
		<string>${EXPORT_PROFILE}</string>
	</dict>"
else
  SIGNING_XML="	<key>signingStyle</key>
	<string>automatic</string>"
fi
cat > "$OPTIONS" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>app-store-connect</string>
	<key>destination</key>
	<string>$DESTINATION</string>
	<key>teamID</key>
	<string>$TEAM</string>
$SIGNING_XML
	<key>uploadSymbols</key>
	<true/>
	<key>manageAppVersionAndBuildNumber</key>
	<false/>
</dict>
</plist>
PLIST

echo "==> 导出（destination=${DESTINATION}）"
nice -n 19 "${XCODEBUILD[@]}" -exportArchive \
  -archivePath "$ARCHIVE" -exportPath "$EXPORT" -exportOptionsPlist "$OPTIONS" \
  -allowProvisioningUpdates ${AUTH[@]+"${AUTH[@]}"}

if [[ "$DESTINATION" == export ]]; then
  IPA="$(ls "$EXPORT"/*.ipa)"
  echo "==> 完成：$IPA"
  # 打印签名身份与权限，确认 aps-environment = production
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  unzip -q "$IPA" -d "$TMP"
  APP_PATH="$(ls -d "$TMP"/Payload/*.app)"
  /usr/bin/codesign -dv "$APP_PATH" 2>&1 | grep -E '^(Authority|TeamIdentifier|Identifier)=' | head -3
  /usr/bin/codesign -d --entitlements :- "$APP_PATH" 2>/dev/null
else
  echo "==> 已上传到 App Store Connect（构建号 ${BUILD_NUMBER}），处理完成后在 TestFlight 里可见"
fi
