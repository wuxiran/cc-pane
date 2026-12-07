# 119 · 手机 ⇄ 电脑文件传输

> 状态：电脑侧（cc-panes-web 接口、推送、桌面 UI、MCP、ctl）已实现；iOS / Android 客户端按本文接口另行实现。

## 1. 目标

- 电脑 → 手机：用户在文件树里右键、Agent 调 MCP、脚本调 ctl，都能把文件发到已配对手机；手机收到推送后自动下载，大文件可续传。
- 手机 → 电脑：App 内选文件 / 系统分享到 CC-Panes，流式上传，不再走 base64 JSON、不再有 25 MB 上限。
- 走现有的配对与连接（设备令牌 + 局域网 / Tailscale），不引入中转服务器。

## 2. 记录

Transfer 是一条传输记录，两个方向：

- `toPhone`：**不复制文件**，只记电脑上的绝对路径和创建时的 size / mtime。下载时源文件没了 → 410。
- `toComputer`：上传内容落在 `<data_dir>/uploads/`（与 `/api/attachments/file` 同一目录、同一套文件名清洗：只留文件名本身，空白和 shell 特殊字符换成 `_`，前缀 `YYYYmmdd_HHMMSS_<6 位随机>_`）。

存储：`<data_dir>/transfers/records/<id>.json`，**一条记录一个文件**。桌面 app（新建 toPhone、删除）和 cc-panes-web（下载、ack、上传、推送标记、删除）是两个进程，跨进程没有锁：

- 新建只写新文件，删除只删文件，两进程互不覆盖；
- 读-改-写（ack、推送标记）只发生在 web 进程，用进程内锁串行化。

默认 7 天过期；web 进程启动时和每小时清理过期记录。**清理只删记录**，不动源文件和上传文件。

### JSON（camelCase）

```json
{
  "id": "uuid",
  "direction": "toPhone" | "toComputer",
  "fileName": "report.pdf",
  "size": 12345,
  "mimeType": "application/pdf",
  "path": "/Users/x/proj/report.pdf",
  "note": "可选附言",
  "sender": "desktop" | "agent" | "cli" | "device",
  "senderLabel": "Claude Code · proj" | "wu 的 iPhone",
  "targetDeviceId": null,
  "sourceDeviceId": null,
  "sessionId": null,
  "createdAt": 1733500000000,
  "expiresAt": 1734100000000,
  "deliveredTo": ["device-id"],
  "delivered": false
}
```

`delivered` 按调用方现算：设备令牌调用 = 本设备是否已 ack；本机 / 网页会话 = 是否至少一台设备已 ack。另外还会带 `sourceMtime`、`pushedAt` 两个内部字段，客户端忽略即可。

## 3. HTTP（cc-panes-web，均需鉴权：设备令牌或 Web 登录会话）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/transfers?since=<ms>` | 设备令牌：只返回 toPhone 且目标是本设备或 null、未过期的；本机 / 网页会话：全部。`{ "transfers": [...] }`，createdAt 降序。`since` 只返回 createdAt 更大的 |
| POST | `/api/transfers` | `{ path, deviceId?, note?, sender?, senderLabel? }` → 记录。路径必须是绝对路径、存在的普通文件：不存在 404，目录 / 相对路径 400 |
| GET | `/api/transfers/{id}/content` | 流式下载。单段 `Range`（`a-b` / `a-` / `-n`）→ 206 + `Content-Range`；越界 → 416 + `Content-Range: bytes */size`；多段或语法不认识 → 忽略，回 200 整文件。总带 `Accept-Ranges: bytes`、`Content-Length`、`Content-Type`、`Content-Disposition: attachment; filename="…"; filename*=UTF-8''…` |
| POST | `/api/transfers/{id}/ack` | 设备下载完成后确认（幂等）。本机 / 网页会话调用无副作用 |
| DELETE | `/api/transfers/{id}` | 删除记录 → 204 |
| PUT | `/api/transfers/upload?fileName=<名>&sessionId=<可选>` | 原始请求体流式写盘（先写 `.partial-*`，完整后改名），单文件 4 GiB 上限：`Content-Length` 超限直接 413，流式超限中途 413 并删除半截文件。返回 toComputer 记录 |

设备只能访问（下载 / ack / 删除）自己看得见的 toPhone，以及自己上传的 toComputer；其余一律 404，不泄露记录是否存在。设备令牌验不过 → 401。

旧版电脑端没有这些接口 → 404，客户端应提示「电脑端版本太旧」并隐藏入口。

## 4. 推送

web 进程每 3 秒扫一次记录：toPhone、没推过、没过期、创建不超过 10 分钟的，推给目标设备（`targetDeviceId` 为 null 时推给全部已登记设备），推完写 `pushedAt`。桌面 app 写的记录也走这条路，所以桌面 app 不需要和 web 进程通信。没配 APNs 时不推、也不标记；超过 10 分钟的不补推，免得 web 晚启动时把旧传输再推一遍。

APNs 负载：

```json
{
  "aps": {
    "alert": { "title": "<电脑名> 发来文件", "body": "<文件名> · <大小>\n<附言>" },
    "sound": "default",
    "thread-id": "cc-panes-transfers",
    "content-available": 1
  },
  "kind": "transfer",
  "type": "transfer",
  "transferId": "…",
  "computerInstanceId": "…"
}
```

不带 `sessionId`（App 不会当成会话去打开）；`apns-collapse-id` = `transfer:<id>`。设备在手机上关掉推送（注销登记）就收不到。

## 5. 电脑侧入口

- **文件树**：右键文件 →「发到手机」。没有已配对设备时提示去配对；只有一台时直接发；多台时弹框选「所有已配对设备」或某一台。
- **传输记录**：设置 → Web 访问 → 其他设备，列在已配对设备下面。双向显示文件名、方向、大小、时间、是否送达（附收到的设备名）、附言；toComputer 可「在文件管理器中显示」「复制路径」；每条可撤回 / 删除记录。桌面端靠 `transfers-changed` 事件即时刷新。
- **上传通知**：桌面 app 每 3 秒扫记录，本次运行期间新出现的 toComputer 弹系统通知「<设备名> 发来 <文件名>」（app 启动前已有的不补通知）。
- **MCP**：core 工具 `send_to_phone(path, note?, deviceId?)`。相对路径按调用会话的项目目录解析，`~/` 展开家目录；sender = agent，senderLabel =「Claude Code · <项目名>」。返回 `pairedDevices`，为 0 时附 `hint`，提示 Agent 别说「已发到手机」。
- **ctl**：`cc-panes-ctl send <path> [--note …] [--device <id 或设备名>]`。直接写记录，不需要桌面 app 在跑；sender = cli。

## 6. 手机侧（实现约定，见各客户端）

- 拉取：前台时对每台在线电脑每 15 秒 `GET /api/transfers`；收到 `type=transfer` 推送立即拉。未 delivered 的 toPhone 自动下载，完成后 ack。
- iOS：后台 URLSession 下载到 `Documents/CC-Panes 收件箱/<电脑名>/`；`UIFileSharingEnabled` + `LSSupportsOpeningDocumentsInPlace` 让「文件」App 可见；QuickLook 预览、分享。发送走 App 内选择 + Share Extension。
- Android：下载到 `Download/CC-Panes/`（MediaStore）并发系统通知；`ACTION_SEND` / `ACTION_SEND_MULTIPLE` 分享入口。
- 上传一律 `PUT /api/transfers/upload` 流式。

## 7. 不做 / 以后

- 不在公网中转：不在同一局域网、也没有 Tailscale 时传不了（与终端连接相同）。
- 不做文件夹传输（先打包）。
- 记录过期只删记录；上传目录的清理沿用现有策略。
