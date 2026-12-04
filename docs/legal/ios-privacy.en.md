# CC-Panes for iOS — Privacy Policy

Effective date: December 3, 2026 · [简体中文](ios-privacy.zh-CN.md)

This policy covers the iPhone app "CC-Panes" (bundle ID `com.ccpanes.ios`, "the app"). The app is the mobile
companion of the open-source project [CC-Panes](https://github.com/wuxiran/cc-pane) and lets you view and control
the CC-Panes desktop app running on **your own computer**.

## In short

We do not collect any of your data. The app has no accounts, there are no servers operated by us, and it contains
no analytics, advertising, crash-reporting or tracking SDKs. Your data travels only between your phone and the
computers you paired, and is stored only on those devices.

## Where your data goes

| Data | Purpose | Where it goes |
| --- | --- | --- |
| Terminal output, text you type, agent chat content | Showing and controlling sessions on your computer | Directly between your phone and your paired computer (LAN, Tailscale or an address you configured) |
| Photos, camera captures, file attachments | Sent to a terminal or chat on your computer when you choose to | Uploaded only to your paired computer |
| Device pairing token | Lets your computer recognize this phone | Issued by your computer, stored in the iOS Keychain |
| Push token (APNs device token) | Alerts when a session finishes or waits for input | Registered only with your paired computers; your computer sends the notification through Apple Push Notification service (APNs) |
| API keys for "local models" (optional) | Calling the model provider you chose directly from the phone | Keys stay in the Keychain; requests go straight from the phone to that provider, whose privacy policy applies |
| Computer addresses and names, settings, favorites, offline copies of sessions | Available next time you open the app | Stored only on the phone, inside the app's sandbox; never uploaded |

We, the developer, receive none of the above.

## Permissions

The app asks for a permission only when you use the related feature; declining does not affect anything else.

- **Local network** — find and connect to computers running CC-Panes on your LAN.
- **Camera / Photos** — when you tap "take photo" or "choose image" to send a picture to a session.
- **Microphone / Speech recognition** — when you tap voice input, to turn speech into text in the input field
  (on-device where supported, otherwise via Apple's speech recognition service). Nothing is sent automatically.
- **Notifications** — when you turn on session alerts in Settings.

## Demo mode

"Try the demo" on the connection screen uses sample data bundled in the app and works fully offline: no network
access, no commands executed, no attachments uploaded.

## Deleting data

- Removing a computer in the app's Computers panel deletes its pairing token; Settings can clear offline-sync data.
- Deleting the app removes all of its data from the phone (iOS may keep Keychain tokens until the app is
  reinstalled; remove the computer in the app to clear them).
- Data on your computer is managed by your own CC-Panes desktop app.

## Children

The app is a developer tool, is not directed at children under 13 and does not knowingly collect their information.

## Changes and contact

Changes to this policy will be published on this page with a new effective date. Questions and feedback:
[GitHub Issues](https://github.com/wuxiran/cc-pane/issues).
