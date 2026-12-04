# App Store 元数据草稿 · 简体中文（主语言 zh-Hans）

> App 记录：名称「CC-Panes」，Bundle ID `com.ccpanes.ios`，SKU `ccpanes-ios`，主要语言 简体中文。
> 只上架 iPhone App（iPad 版 `com.ccpanes.ipad` 暂不提交）。字数限制按 App Store Connect 计（字符数）。

## 名称（≤30）

CC-Panes

## 副标题（≤30）

随时查看电脑上的 AI 编程会话

## 推广文本（≤170，可随时改，不需要审核）

出门在外也能盯住电脑上的 Claude Code / Codex：看进度、批准改动、回一句话，再把手机放回口袋。先点「先看看演示」，不用电脑也能体验全部界面。

## 描述

CC-Panes 是桌面版 CC-Panes 的手机伴侣。电脑上用 CC-Panes 跑着好几个命令行 AI 编程会话（Claude Code、Codex 等）时，用 iPhone 就能随时看到它们在做什么，并在需要你的时候接手。

【终端镜像】
· 按电脑上的布局分组列出所有终端会话，一眼看到谁在等你、谁在跑、谁已经做完
· 阅读排版：按手机宽度重新折行，电脑上的窗口尺寸完全不受影响
· 选项菜单自动变成原生按钮，审批改动一点即可
· 按键栏提供 esc、⌃C、⇧Tab、方向键等常用键；支持语音输入与拍照 / 图片 / 文件附件

【Agent 对话】
· 原生聊天界面查看与继续电脑上的 Agent 对话，流式显示回复、工具调用和计划
· 权限请求直接在手机上允许或拒绝

【编排】
· 一个 master 派出的多个 worker 归在一起，进度、等待、完成状态一目了然

【工作区】
· 「继续」列出最近的对话，一点就续接；收藏常用对话
· 在任意项目里新建 Claude Code / Codex / 终端会话

【多台电脑】
· 同时连接多台电脑，局域网与 Tailscale 自动择优，断网重连、离线同步最近的会话
· 会话做完、等你输入时提醒

【隐私】
CC-Panes 没有账号、没有我们自己的服务器，不做任何统计或跟踪。手机只和你用配对码配对的、你自己的电脑直接通信，设备令牌保存在本机钥匙串。

使用前需要在电脑上安装并运行 CC-Panes 桌面版（开源，见支持网址）。没有电脑也可以在连接页点「先看看演示」，用内置示例数据体验。

## 关键词（≤100，逗号分隔不加空格）

终端,远程,AI编程,编程助手,命令行,开发者工具,Agent,编排,会话,镜像,工作区,配对,局域网,SSH,代码审查

> 未使用其他公司的商标（Claude、Codex 等只出现在描述的兼容性说明里）。

## 此版本的新内容（1.0.0）

首个版本：终端镜像（阅读排版 / 按键栏 / 附件）、Agent 对话、编排视图、工作区「继续」与收藏、多电脑同时在线、会话提醒、内置演示模式。

## 类别

- 主要类别：开发者工具（Developer Tools）
- 次要类别：效率（Productivity）

## 年龄分级问卷（结果 4+）

| 项目 | 回答 |
| --- | --- |
| 卡通 / 写实暴力、恐怖、成人内容、粗俗幽默、医疗信息、酒精烟草毒品、赌博、竞赛 | 无 |
| 不受限制的网页访问（内置浏览器） | 否 |
| 用户生成内容 / 用户之间公开交流 | 否（内容只在用户自己的手机和电脑之间，没有其他用户能看到） |
| 消息与聊天 | 否（Agent 对话是用户和自己电脑上的 AI 工具对话，不与其他人通信） |
| 广告 | 否 |
| 应用内购买 | 否 |
| 家长控制 / 年龄验证 | 无 |

> 若问卷问到「AI 生成内容 / 聊天机器人」：App 本身不提供 AI 服务，只显示用户自己电脑上运行的工具输出；按「无 / 不频繁」作答并在审核备注说明。

## App 隐私（App Privacy）

- 数据收集：**不收集数据（Data Not Collected）**
- 理由：开发者没有服务器、不接入任何分析 / 广告 / 崩溃上报 SDK。终端内容、对话、附件、APNs 推送令牌只发送到用户自己配对的电脑（用户自己运营的服务端），开发者和第三方都拿不到；推送由用户自己的电脑经 Apple APNs 发出。
- 「本机模型」功能：用户自行填写的模型 API 密钥只存在本机钥匙串，请求由手机直接发给用户选定的模型服务商，开发者不经手。
- 跟踪（Tracking）：否；隐私清单 `PrivacyInfo.xcprivacy` 中 `NSPrivacyTracking = false`、`NSPrivacyCollectedDataTypes` 为空。

## 网址

- 支持网址（Support URL）：https://github.com/wuxiran/cc-pane/issues
- 营销网址（Marketing URL，可选）：https://github.com/wuxiran/cc-pane
- 隐私政策网址：https://github.com/wuxiran/cc-pane/blob/main/docs/legal/ios-privacy.zh-CN.md
  （英文版 https://github.com/wuxiran/cc-pane/blob/main/docs/legal/ios-privacy.en.md；两份合入 main 后生效）

## 价格与销售范围

- 免费
- 销售范围：除中国大陆以外的全部国家和地区（中国大陆需要 ICP / 其他资质，暂不上架）

## 截图

`screenshots/6.9/*.png`（1320×2868）。App Store Connect API 里 6.9 英寸 iPhone 对应的 `screenshotDisplayType` 是 `APP_IPHONE_67`（没有 `APP_IPHONE_69`）；两种语言共用同一组中文界面截图。

## 出口合规

`ITSAppUsesNonExemptEncryption = NO`：只用系统提供的 HTTPS / TLS（URLSession），没有自带或私有加密算法。

## 审核备注（App Review Information → Notes）

见 `metadata.en.md` 的英文版（审核团队默认读英文）。中文要点：
1. CC-Panes 是用户自己电脑上 CC-Panes 桌面版的远程伴侣，需要先在电脑上配对，审核环境没有电脑。
2. 请在首屏连接页点最上方的「先看看演示 / Try the demo」：App 会加一台不联网的「演示电脑」，全部界面（终端、Agent 对话、编排、工作区、收藏、设置）都能操作；输入只在本机回显，附件不会上传。顶部橙色横幅「退出演示」回到连接页。
3. 没有账号、不需要登录、没有内购。
4. 相机 / 照片 / 麦克风 / 语音识别只在用户主动点拍照、选图、语音输入时使用；本地网络权限用于发现局域网里的电脑。

- 登录信息：不需要（无账号体系）
- 联系人：请在 App Store Connect 里填写开发者本人的姓名、电话、邮箱
