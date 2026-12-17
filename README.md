# Multigravity Desktop

**简体中文** | [English](README_EN.md)

面向官方 [Multigravity (`mgy`)](https://github.com/GHSaiMo/antigravity-mobile) 本地网关的开源桌面伴侣客户端，基于 **Tauri v2（Rust + React + TypeScript）** 构建。

不用每次开黑框敲命令，也不用记一堆环境变量——直接双击运行，把官方 `mgy` 网关收进系统托盘，开机自启、状态总览、手机高清扫码配对、设备吊销、常用 `.env` 配置、实时日志以及官方 `mgy` 一键检查更新都在一个干净的窗口里搞定。

> 本项目是社区伴侣壳，完整复用官方 [GHSaiMo/antigravity-mobile](https://github.com/GHSaiMo/antigravity-mobile) 发布的 `mgy` 可执行文件与 CLI v1 `--json` 协议，不修改网关核心逻辑，也不劫持用户数据。

## 界面预览

| 浅色模式 | 深色模式 |
| :---: | :---: |
| ![浅色运行总览](docs/preview-light.png) | ![深色运行总览](docs/preview-dark.png) |

## 主要功能

- **系统托盘常驻与静默托管**：无控制台黑框拉起官方 `mgy`；点击窗口关闭按钮会销毁 WebView 仅保留后台托盘常驻，降低空闲内存占用；托盘退出时自动干净停止受管网关进程。
- **完整接入官方 `mgy` CLI v1 `--json` 协议**：覆盖 `envelope.v1`、`version.v1`、`status.v1`、`stop.v1`、`pair.v1`、`devices.v1`、`update.v1` 全部 7 项能力，对旧版 `mgy` 自动降级并给出升级指引。
- **单所有权冲突防护**：自动识别端口上已运行的外部 `mgy` 进程或系统后台服务，支持一键优雅接管（`mgy stop --json`）或在界面内直接卸载系统后台服务，避免多实例冲突。
- **运行总览与多端点直达**：实时查看本地网关、上游 Antigravity 连接、E2EE 加密与已配对设备数，提供本机 / 中继 / 局域网地址一键复制与打开，以及 `mgy` 程序、数据目录、`.env` 配置文件的一键定位。
- **高清扫码配对与实时回执**：通过 `mgy pair --json` 在内存中生成一次性高清二维码，并后台等待手机端扫码回执（`mgy pair --wait-session`），刷新或切页自动取消旧等待。
- **在线 / 离线设备管理**：无论网关处于运行还是停止状态，都可直接查看已授权设备列表、吊销单台设备或一键清空全部设备。
- **官方 `mgy` 一键下载与更新管理**：尚未安装 `mgy` 时可在界面内直接从官方 Releases 下载并校验 SHA-256 落盘（Windows 正式发行版在可写目录优先放在程序同目录，只读安装目录、开发构建及 macOS / Linux 统一存放在 `~/.multigravity/bin`）；已安装独立版支持应用内自动执行「停止网关 → SHA-256 校验替换 → 重新拉起」，Winget / Homebrew 安装版直接给出精确升级命令。
- **桌面端自身检查与双形态更新**：支持自动与手动检测本仓库 GitHub Releases 新版本（获取到 Release Notes 时同步展示更新说明）；Windows 安装版可校验 SHA-256 后拉起覆盖安装，Windows 便携版支持单文件原地热替换并自动重启，macOS / Linux 提供新版提醒与一键跳转下载。
- **网络代理与 GitHub 镜像加速**：内置「直连 / 系统代理 / 自定义代理」三档网络模式（默认自动读取环境变量与 Windows 系统代理）以及可选的 GitHub 镜像加速源前缀，覆盖桌面端更新检查/下载与官方 `mgy` 一键下载，全程保持强制 SHA-256 校验；自定义代理与系统代理环境变量也会透传给已有 `mgy` 原地更新（已有 `mgy` 在无环境变量时的代理探测行为由官方 CLI 决定）。
- **实时脱敏日志、白名单 `.env` 编辑与界面语言**：实时流式查看受管网关日志（支持级别筛选、搜索、向上滚自动暂停、一键复制脱敏日志）；设置页采用白名单原子写回 `.env`，完整保留原文件注释与自定义环境变量，并支持与上游对齐的 20 种界面及托盘语言，默认跟随系统，内置词典按需离线加载，以及跟随系统 / 浅色 / 深色三档外观持久化切换。

## 快速开始

1. 前往本仓库 [Releases](https://github.com/HelloWorldGitHub114/multigravity-desktop/releases) 下载对应平台的压缩包或安装包并运行。
2. 若本机已安装官方 [`mgy`](https://github.com/GHSaiMo/antigravity-mobile/releases/latest)（支持独立可执行文件、Winget 或 Homebrew；建议 `v1.3.3` 及以上），程序会自动探测同目录、`PATH` 与常见安装路径；若尚未安装，直接点击界面里的 **「一键下载官方 mgy」** 即可自动拉取并完成校验，也可在「设置 → `mgy` 程序路径」手动指定。

### 选择安装包

| 平台 | 推荐下载 | 安装与启动 |
| --- | --- | --- |
| Windows x64 | `windows-x64-setup.exe` | 双击安装，之后从开始菜单打开。便携使用可选 `windows-x64-portable.zip`，解压后运行程序。 |
| macOS Apple Silicon | `macos-arm64.dmg` | 打开磁盘映像，把应用拖到“应用程序”，再从该目录打开。 |
| Ubuntu / Debian x64 | `linux-amd64.deb` | 用软件安装器打开并安装，从应用菜单启动。 |
| 其他 Linux x64 桌面 | `linux-x86_64.AppImage` | 在文件属性中勾选“允许作为程序执行”，双击运行。需支持 FUSE 并装有 EGL 和 OpenGL 图形库。 |

macOS 应用使用本地签名，尚未经过 Apple 公证。若首次打开受到拦截，确认下载来源后，进入“系统设置 → 隐私与安全性”，找到 Multigravity Desktop 并选择“仍要打开”。

桌面端偏好保存在 `~/.multigravity/multigravity-desktop.json`。Windows 支持安装版和便携版应用内更新，macOS 和 Linux 可从更新提示前往下载页。Linux 安装包由 Ubuntu 22.04 构建，具体产物见对应版本的发布页。

## 本地开发与构建

前置环境：Node.js 20+、`pnpm`、Rust 1.85+ 以及平台对应的 Tauri v2 构建依赖。

```bash
pnpm install
pnpm tauri dev
```

构建生产包：

```bash
pnpm tauri build
```

仅构建便携可执行文件（不打包安装程序）：

```bash
pnpm tauri build --no-bundle
```

## 开源协议

基于 [MIT License](LICENSE) 开源。图标原型与本地网关协议归属官方项目 [GHSaiMo/antigravity-mobile](https://github.com/GHSaiMo/antigravity-mobile)。
