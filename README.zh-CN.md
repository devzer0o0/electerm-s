# Electerm S

[English](README.md) · **简体中文**

**[下载 Electerm S 6.7.0 · macOS Apple Silicon（ZIP）](https://github.com/devzer0o0/electerm-s/releases/download/v6.7.0/Electerm-S-6.7.0-macOS-arm64.zip)** · [版本说明](https://github.com/devzer0o0/electerm-s/releases/tag/v6.7.0) · [SHA-256 校验文件](https://github.com/devzer0o0/electerm-s/releases/download/v6.7.0/Electerm-S-6.7.0-macOS-arm64.zip.sha256)

适用于 macOS 15 及以上的 Apple Silicon Mac。解压 ZIP，将 `Electerm S.app` 拖入“应用程序”文件夹后打开。升级前请退出旧版并备份工作区。

> 公开包使用临时签名（ad hoc），未经 Apple 公证。若首次打开时 macOS 提示无法验证开发者，请先核对下载来源和校验值，再参考 [Apple 的说明](https://support.apple.com/zh-cn/102445)。签名变化可能需要重新授权钥匙串。

**Electerm 的 Rust 重构极速版，专为 Apple Silicon Mac 优化。**

Electerm S 是基于 [Electerm](https://github.com/electerm/electerm) 的独立精简版，仅支持 **macOS 15 及以上**。它保留了本地终端、SSH、SFTP 和 FTP，移除了 RDP、VNC、SPICE、Telnet、串口和内置浏览器等功能。想在 Mac 上快速打开终端、登录服务器和传文件，可以从这个版本开始。

> A streamlined, independent Rust rewrite of Electerm for macOS, optimized for Apple Silicon. Local shells, SSH, SFTP and FTP, with a native UI and no Electron runtime.

## 在 M4 Pro 上，打开终端快了多少？

从启动应用到本地终端首次正确应答，Electerm S 6.7.0 的中位耗时为 **225 毫秒**，原版 Electerm 6.6.6 为 **907 毫秒**。每次启动约省 **0.68 秒**。连续输出 512 KiB 文本后，终端应答耗时从 32.97 毫秒降至 6.81 毫秒。

![Electerm S 与原版实测对比。终端就绪耗时降低 75.2%，批量输出耗时降低 79.4%，进程树 RSS 降低 83.1%，应用体积缩小 82.3%。](docs/performance-6.7.0.svg)

两款 ARM64 应用在同一台 Apple M4 Pro 上各预热一次，再交替测试 6 轮。两版在功能范围、终端引擎和默认配置上都有差异。上述结果衡量本地终端，SSH 握手和网络传输速度未纳入测试。

[测试方法与逐轮结果](docs/PERFORMANCE.md) · [原始数据 CSV](docs/performance-6.7.0.csv) · [使用手册](docs/NATIVE-6.7.0.md) · [书签功能对照](docs/BOOKMARKS.md)

## 原生实现

Rust 管理会话和工作区，Rune 使用 Metal 绘制界面，Alacritty 处理 PTY 和 VT。SSH 与 SFTP 可以复用一次登录。应用调用系统 OpenSSH、curl 和钥匙串，使用少量 Objective-C 接入 macOS 设备所有者验证。构建和运行客户端都不需要 Electron、Node.js 或 WebView。可选的终端传输工具作为独立进程运行。

## 在 macOS 运行

应用包最低系统版本为 macOS 15，开发与测试面向 Apple Silicon，Intel Mac 未验证。需要 Xcode Command Line Tools 和新版稳定版 Rust，验证时使用 Rust 1.100.1。Rune 固定到 Cargo.lock 中的 Git 提交，首次构建可能需要下载依赖。以下命令从仓库根目录运行。

```sh
scripts/package-mac
open "dist/Electerm S.app"
```

如需打入 trzsz 与 Zmodem 工具，首次构建运行 `ELECTERM_S_TRANSFERS=1 scripts/package-mac`，需要 Homebrew。后续构建自动复用项目的 `temp/transfer-tools`。

构建脚本只更新项目下的同名本地包，未做公证。首次打包可通过环境变量 `ELECTERM_S_SIGN_IDENTITY` 指定本机代码签名证书的 SHA-1 标识。后续默认沿用本地包中的证书，找不到对应私钥时停止。没有原包和指定证书时才使用临时签名。开发时也可以执行 `scripts/cargo run --locked`。脚本优先使用 PATH 中的 Cargo，找不到时使用项目忽略目录中的本地工具链缓存。选择系统标题栏后需重启。

## 本机授权

首次访问连接凭据、登录脚本或命令归档时，应用请求一次 macOS 设备所有者验证。系统支持 Touch ID 时可用指纹，也可使用系统提供的其他验证方式。验证通过后只在登录钥匙串中记住本机授权，正常重连、重启和复用同一签名的升级均可复用。取消后本次运行不会继续弹窗，重启可重试。要撤回授权，可退出应用，在钥匙串访问中仅删除服务 `org.electerm.s.native.authorization` 的 `device-owner-v1` 项。

密码、脚本和私钥仍分别存放在系统钥匙串，访问被拒绝时显示错误。应用不自动批准系统授权，不缓存明文口令来免除验证。若锁定钥匙串，请先解锁。服务器口令、SSH 多因素认证和系统文件权限仍按各自规则处理。临时签名不能保证更新后的访问权限，请使用同一开发证书。不要让未签名的调试构建指向正式工作区。

## 6.7.0 功能

| 模块 | 使用方式 | 范围 |
| --- | --- | --- |
| 终端 | ⌘F 搜索，⌘D 左右分屏，⇧⌘D 上下分屏。书签可自定义编码、环境变量、背景色、图片预览和输出记录 | 两个终端同屏，图片支持 OSC 1337 内嵌 PNG |
| 连接 | SSH 多跳、证书、Agent 指纹、代理、隧道和动态 MFA。可引用另一个书签的口令 | 每跳独立身份使用 OpenSSH 别名，OTP 不保存 |
| 监控 | 在 SSH 会话查看 CPU、内存、根分区用量和自定义命令结果 | 复用已认证连接，采集依赖远端系统命令 |
| 文件 | 远程文本编辑和比较，Finder 拖放、批量传输与删除，可选 trzsz 和 Zmodem | 编辑限 1 MiB 以内的 UTF-8 普通文件，文件面板和终端传输独立 |
| 书签 | ⌘K 搜索，多级分类、固定侧栏、拖排、多选、按组打开，预览后导入 JSON 或 OpenSSH 配置 | 支持同 ID 同目标的元数据更新。导入会过滤敏感字段 |
| 主题与同步 | 主题对比度和高对比度副本，私有 Gist、WebDAV、自定义 HTTPS 存储 | 本次运行可开启自动同步。检测到远端变化时暂停并提示确认 |

用 ⌘K 打开书签搜索。新建、导入和导出工具位于书签编辑页。首次使用可按 ⌘F 搜索终端内容，按 ⌘D 左右分屏。

## 数据边界

- 工作区为 `~/Library/Application Support/Electerm S/workspace.json`，同一目录只允许一个写入实例。日常启动不会访问原版数据库。SSH 使用本机 OpenSSH 配置与主机密钥信任记录。
- 书签编辑页支持 JSON 和 OpenSSH 配置导入。JSON 新增书签会分配新 ID，清除可执行路径、密钥、跳板和隧道等选项。请核对目标、重新配置认证及路由后再连接。含多级跳板的旧备份会停止导入。不支持的协议会跳过。
- 密码由原生版专用钥匙串服务保存。使用绝对路径的 `ELECTERM_S_DATA_DIR` 可指定隔离目录，同时关闭钥匙串读写。服务端口令不会随书签导出。书签、历史和同步文件仍可能包含主机、用户和目录信息。
- 手动同步覆盖远端专用文件，内容为部分书签元数据、字号、主题名、侧栏图标和双击偏好。配置了代理、跳板或 SSH 配置文件的书签不上传。请使用自己的私有存储。
- 原始输出日志和同步文件都可能包含敏感信息。两项功能默认关闭。
- FTP 用目录检查同名冲突，远端并发写入可能导致冲突。取消传输可能留下不完整的远程文件。

## 从原版迁移

已有 Electerm S 原生工作区的用户可以直接升级。使用 Electron 版的用户请先备份数据，在原版导出 JSON，然后在原生版书签编辑页导入并核对预览。密钥和登录选项需要重新配置。两版使用独立的数据目录。此仓库只提供原生客户端的源码，旧版数据库、解密工具、个人工作区和签名应用均未随附。

SSH 和本地书签的登录脚本仍可在「书签 → 身份验证 → 登录脚本」中编辑。连接和重连会执行脚本，测试连接不会执行。SSH Expect 按单行提示匹配，超时 10 秒后停止后续步骤。可通过终端底栏手动停止。

## 验证

```sh
scripts/check
```

此命令依次运行格式检查、Clippy、带 Rune 场景的调试构建及全部测试。测试依赖仅用于开发。SSH、SFTP 和 FTP 测试均使用本机回环地址。SSH 测试每次生成临时主机密钥及密码，在临时目录固定主机密钥。迁移测试使用合成数据，界面测试通过 Rune 事件回放验证布局和交互。

构建签名包后，可用它验证 SSH 口令回调和迁移接口。界面回放仍使用带调试场景的二进制文件。

```sh
ELECTERM_S_TEST_APP="$PWD/dist/Electerm S.app/Contents/MacOS/electerm-s" scripts/check
```

运行 `scripts/check` 后可生成离屏预览。场景有 `home`、`bookmark`、`settings`、`themes`、`terminal` 和 `files`。

```sh
target/debug/electerm-s --scene home --size 1480x850 --scale 1 --snap /tmp/electerm-home.png --settle
```

## 来源与许可

以 [MIT + NO CLAUDE 许可证（MITNC-1.0）](LICENSE) 发布。源自 ZHAO Xudong 的 [Electerm](https://github.com/electerm/electerm)：应用图标和字标来自 Electerm 资源包，继续沿用 Electerm 的 [MIT 许可证](LICENSE.electerm)，界面图标来自 Ant Design。主题及翻译数据来自 Electerm 的主题和语言包。相关许可证随源码和应用包保留。

可选的独立传输进程 [trzsz-go](https://github.com/trzsz/trzsz-go) 与 [lrzsz](https://www.ohse.de/uwe/software/lrzsz.html) 分别按 MIT 和 GPL 许可提供。包含传输工具的应用包在 `Contents/Resources/TransferTools` 中保留许可、lrzsz 对应源码归档和构建脚本。
