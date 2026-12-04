# App Store metadata draft · English (en-US)

> App record: name "CC-Panes", bundle ID `com.ccpanes.ios`, SKU `ccpanes-ios`, primary language Simplified Chinese.
> iPhone app only (the iPad app `com.ccpanes.ipad` is not submitted yet). Limits are App Store Connect character counts.
> The app UI is Simplified Chinese only. Adding this English localization to the listing is optional; if you add it,
> say so in the description (done below) so English-speaking users are not surprised.

## Name (≤30)

CC-Panes

## Subtitle (≤30)

AI coding sessions on the go

## Promotional text (≤170)

Keep an eye on the Claude Code and Codex sessions running on your computer: check progress, approve edits and reply from your iPhone. Tap "Try the demo" — no computer needed.

## Description

CC-Panes for iPhone is the companion to CC-Panes on your desktop. When your computer is running several command-line AI coding sessions (Claude Code, Codex and others) inside CC-Panes, your iPhone shows what each of them is doing and lets you step in when one needs you.

TERMINAL MIRROR
• All terminal sessions grouped by your desktop layouts — see at a glance which ones are waiting for you, running or done
• Reading mode re-wraps output to the phone's width without resizing anything on the computer
• Option menus become native buttons, so approving an edit is one tap
• Key bar with esc, ⌃C, ⇧Tab and arrows; voice input; photo, image and file attachments

AGENT CHAT
• Native chat view for the agent conversations on your computer, with streaming replies, tool calls and plans
• Allow or deny permission requests right from the phone

ORCHESTRATION
• Workers dispatched by a master session are grouped together with their progress

WORKSPACES
• "Continue" lists your recent conversations — tap to resume; favorite the ones you use often
• Start new Claude Code, Codex or shell sessions in any project

MULTIPLE COMPUTERS
• Stay connected to several computers at once; LAN and Tailscale routes are picked automatically, with reconnect and offline sync of recent sessions
• Notifications when a session finishes or waits for input

PRIVACY
No account, no servers of ours, no analytics or tracking. Your phone talks only to the computers you paired with a pairing code; device tokens stay in the iOS Keychain.

Requires the free, open-source CC-Panes desktop app running on your computer (see the support URL). No computer yet? Tap "Try the demo" on the first screen to explore every screen with built-in sample data.

The app's interface is currently in Simplified Chinese.

## Keywords (≤100, comma-separated, no spaces)

terminal,remote,AI coding,coding agent,command line,developer tools,orchestration,session,SSH,mirror

## What's new (1.0.0)

First release: terminal mirror (reading mode, key bar, attachments), agent chat, orchestration view, Continue and favorites, multiple computers online at once, session notifications, built-in demo mode.

## Category

- Primary: Developer Tools
- Secondary: Productivity

## Age rating (result: 4+)

All content descriptors: None. Unrestricted web access: No. User-generated content / messaging with other users: No — content only travels between the user's own phone and own computer. Advertising: No. In-app purchases: No.

## App Privacy

- **Data Not Collected.** The developer runs no servers and ships no analytics, advertising or crash-reporting SDKs. Terminal output, chats, attachments and the APNs device token are sent only to the computers the user paired (servers the user operates); push notifications are sent by the user's own computer through Apple Push Notification service.
- Optional "local models" feature: API keys the user enters stay in the Keychain; requests go directly from the phone to the model provider the user chose.
- Tracking: No (`PrivacyInfo.xcprivacy`: `NSPrivacyTracking = false`, no collected data types).

## URLs

- Support URL: https://github.com/wuxiran/cc-pane/issues
- Marketing URL (optional): https://github.com/wuxiran/cc-pane
- Privacy Policy URL: https://github.com/wuxiran/cc-pane/blob/main/docs/legal/ios-privacy.en.md (live once merged to `main`)

## Pricing and availability

Free. All storefronts except mainland China.

## Export compliance

`ITSAppUsesNonExemptEncryption = NO` — only the system's standard HTTPS/TLS (URLSession); no proprietary or bundled encryption.

## App Review notes

```
CC-Panes is a remote companion for the CC-Panes desktop app running on the user's OWN computer
(open source: https://github.com/wuxiran/cc-pane). Normally the user pairs the phone with that computer
using a 6-digit code shown on the desktop. There is no account, no login and no server operated by us.

Because the review environment has no paired computer, the app includes a built-in DEMO MODE:
1. Launch the app. On the first (connection) screen tap the top item "先看看演示 / Try the demo".
2. A sample "演示电脑" (demo computer) is added. It works fully offline with bundled sample data:
   - 工作区 (Workspace) tab: favorites and "继续" (Continue) recent sessions; tap one to open it.
   - 终端 (Terminal) tab: sessions grouped by layout and the "编排" (orchestration) card; tap a session
     to see its terminal. Typing in the input bar only echoes locally — nothing is executed.
     Attachments (+ button) can be picked but are not uploaded anywhere.
   - 对话 (Chat) tab: an agent conversation with a permission request you can Allow/Deny.
   - Computer button (top right) → 设置 (Settings): notifications, terminal display, offline sync.
3. The orange banner at the top says "演示模式" (demo mode); tap "退出演示" (Exit demo) to return
   to the connection screen.

Permissions: camera / photos / microphone / speech recognition are requested only when the user taps
take-photo, pick-image or voice-input in the terminal or chat input bar. Local network access is used to
discover and connect to the user's computer on the LAN. Notifications are requested only when the user
turns on session alerts in Settings.
```

- Sign-in required: No
- Contact information: fill in the developer's own name, phone and email in App Store Connect
