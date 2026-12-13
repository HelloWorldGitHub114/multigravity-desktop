# Multigravity Desktop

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
- **官方 `mgy` 一键检查与更新**：支持直接检测官方 Releases 新版本；独立安装版可在应用内自动执行「停止网关 → SHA-256 校验替换 → 重新拉起」，Winget / Homebrew 安装版直接给出精确升级命令。
- **实时脱敏日志与白名单 `.env` 编辑**：实时流式查看受管网关日志（支持级别筛选、搜索、向上滚自动暂停、一键复制脱敏日志）；设置页采用白名单原子写回 `.env`，完整保留原文件注释与自定义环境变量，并支持跟随系统 / 浅色 / 深色三档外观切换。

## 快速开始

1. 先安装官方 [`mgy`](https://github.com/GHSaiMo/antigravity-mobile/releases/latest)（支持独立可执行文件、Winget 或 Homebrew；建议 `v1.3.3` 及以上以体验全部 CLI v1 能力）。
2. 前往本仓库 [Releases](https://github.com/HelloWorldGitHub114/multigravity-desktop/releases) 下载对应平台的压缩包或安装包并运行。
3. 程序会自动探测同目录、`PATH` 及常见安装路径下的 `mgy`；若放在自定义目录，在「设置 → `mgy` 程序路径」填入即可。

### 平台支持说明

- **Windows (x64)**：完整支持，提供便携 `.zip` 与 NSIS 安装包（支持无黑框托管、Job Object 防孤儿进程、单实例唤醒、多 DPI 图标与注册表开机自启）。
- **macOS (Apple Silicon)**：提供 `.dmg` 安装包（支持原生红绿灯融合标题栏、单实例唤醒与 `LaunchAgents` 开机自启）。因开源项目未使用付费 Apple Developer 证书公证，首次拖入「应用程序」后若系统提示无法验证开发者，在终端执行一次以下命令即可放行：
  ```bash
  xattr -cr /Applications/"Multigravity Desktop.app"
  ```
- **Linux**：支持从源码构建（已接入 XDG 开机自启、单实例唤醒与 `PR_SET_PDEATHSIG` 进程清理）。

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
