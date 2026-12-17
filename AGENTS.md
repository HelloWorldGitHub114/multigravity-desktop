# AGENTS.md

面向贡献者与 AI 编程助手的项目开发指南。

## 1. 项目定位与上游边界

- **项目定位**：面向官方 [Multigravity (`mgy`)](https://github.com/GHSaiMo/antigravity-mobile) 本地网关的开源社区伴生桌面客户端，基于 **Tauri v2（Rust + React 19 + TypeScript + Vite）** 构建，支持 Windows / macOS / Linux（首发重点体验面向 Windows）。
- **协议边界**：完整复用官方 `mgy` 可执行文件及其 CLI v1 `--json` 契约，覆盖以下 7 项能力并对旧版 `mgy` 提供自动降级与升级引导：
  - `envelope.v1`、`version.v1`、`status.v1`、`stop.v1`、`pair.v1`、`devices.v1`、`update.v1`
- **职责划分**：本仓库只负责桌面壳层（托盘常驻、受管网关启停、单所有权冲突处理、二维码配对与回执、设备管理、实时脱敏日志、白名单 `.env` 编辑、官方 `mgy` 检查与更新）；不修改官方网关核心逻辑，也不劫持 `~/.multigravity` 数据目录。

## 2. 目录结构

```text
src/
  App.tsx                  # 应用壳层、导航、主题切换与全局状态
  lib/api.ts               # Tauri invoke 封装
  lib/i18n.ts              # 语言解析、切换与 useI18n Hook，词典位于 lib/locales/
  lib/types.ts             # 前后端共享类型定义
  pages/
    OverviewPage.tsx       # 运行总览、启停/接管控制、多端点直达与更新入口
    PairPage.tsx           # 内存高清二维码与 pair --wait 实时回执
    DevicesPage.tsx        # 在线/离线已配对设备查看与吊销
    LogsPage.tsx           # 受管网关实时脱敏日志流（级别筛选、搜索、自动暂停）
    SettingsPage.tsx       # 界面语言、路径、网络代理与镜像、开机自启、主题与 .env 白名单即时保存
  styles/app.css           # 浅色/深色主题变量与组件样式

src-tauri/
  Cargo.toml               # 含 custom-protocol 特性与紧凑 release 编译配置
  tauri.conf.json          # app.windows = []（托盘常驻按需建窗）与多尺寸图标列表
  src/
    main.rs                # 桌面端入口（Windows 下隐藏控制台窗口）
    lib.rs                 # Tauri 命令注册、托盘菜单、按需建窗/销毁、三端单实例唤醒与原生 DPI 图标
    mgy.rs                 # 官方 mgy 探测、受管子进程生命周期、CLI v1 --json 编排与日志管道
    updater.rs             # 官方 mgy 零安装 SHA-256 下载托管、网络代理与 GitHub 镜像加速、桌面端自更新检查与 Windows 安装版/便携版双形态升级
    env_config.rs          # .env 白名单解析与原子写回（保留原注释与未知自定义键）
```

## 3. 核心架构与实现约束

1. **单一受管实例与进程安全**
   - 桌面端以无控制台黑框方式拉起官方 `mgy run -qr=false`（并设置 `MGY_DISABLE_REMOTE_UPDATE=1` 避免手机端远程自重启），Windows 绑定 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`、Linux 绑定 `PR_SET_PDEATHSIG(SIGTERM)` 防止桌面端强杀后遗留孤儿网关；实时日志直接读取子进程 stdout/stderr 管道（带缓冲上限与敏感信息脱敏）。
   - 三端统一通过 `tauri-plugin-single-instance` 防止双开并唤醒主窗口；开机自启分别落地于 Windows HKCU Run、macOS `LaunchAgents/*.plist` 与 Linux XDG `~/.config/autostart/*.desktop`。
   - 遇到端口上已存在的外部 `mgy` 进程或系统后台服务时，通过 `mgy stop --json` 优雅接管或在界面内卸载系统服务，避免多实例冲突。
   - 阻塞型 CLI / 网络 / 进程控制命令一律通过 `tauri::async_runtime::spawn_blocking` 执行，防止阻塞 UI 事件循环。

2. **低内存托盘常驻模式**
   - `src-tauri/tauri.conf.json` 保持 `app.windows: []`；首次打开或点击托盘图标时按需通过 `WebviewWindowBuilder` 在主 UI 线程创建窗口。
   - 点击窗口关闭按钮时真正销毁 WebView 释放内存，在 `RunEvent::ExitRequested` 中拦截非显式退出以维持托盘常驻；托盘退出、macOS 原生退出及桌面端自更新交接时会先落盘草稿、干净停止受管网关后再退出进程。

3. **配置持久化、绿色缓存与 `.env` 原子写回**
   - 应用自身偏好（含主题模式、界面语言、代理模式与 GitHub 镜像源）统一写入当前用户 `~/.multigravity/multigravity-desktop.json`，与官方 `mgy` 的按用户隔离体系保持一致；切换界面语言时同步热更新系统托盘右键菜单；托管下载的 `mgy` 可执行文件在 Windows 可写安装/便携目录优先落盘于同级 `mgy.exe`，在只读目录及 macOS / Linux 落盘于 `~/.multigravity/bin/`。
   - Windows 正式发行版在可写安装/便携目录将 WebView2 数据目录收拢至同级 `webview-data`，只读安装目录回退至 `~/.multigravity/desktop-webview`；开发构建或上述候选目录均不可写时交由 WebView2 默认策略处理。
   - `.env` 编辑采用白名单字段原子写回，完整保留原文件注释、排版与未知自定义环境变量；设置页保持即时自动保存交互。

4. **多 DPI 原生图标（Windows）**
   - 窗口任务栏与系统托盘图标按系统 DPI 加载对应像素帧（`src-tauri/icons/icon.ico` 内含多档原生帧），修改图标时同步更新全部尺寸帧，避免低分辨率位图拉伸发糊。

5. **界面风格与窗口形态基线**
   - Windows / Linux 采用无框融合窗口（`decorations(false)` + DWM 阴影）与右上角自绘窗控；macOS 采用原生 `TitleBarStyle::Overlay`（隐藏标题、保留左上角原生红绿灯并在 74px 窄轨顶部留出安全区）；仅「运行总览」顶部展示完整网关状态与启停主控；
   - 浅色模式采用无色偏中性亮白层次（`#fafafb` / `#f3f3f6` / `#ffffff`），深色模式采用纯炭黑层次（`#0e0e11` / `#141418` / `#17171c`）；
   - 按钮统一 8px 圆角现代推钮，主操作使用克制靛蓝（`#5b5bd6`），状态色保持精准克制（离线/停止正红 `#e5484d`，在线翠绿）；
   - 同类操作只保留单一直观入口，日志级别筛选与设置项统一使用自绘分段控件替代原生下拉框；局域网多网卡地址默认单行展示主地址、按需原地展开。

## 4. 构建、测试与验收规范

### 常用命令

```bash
# 安装前端依赖
pnpm install --frozen-lockfile

# 前端类型检查与生产构建
pnpm build

# Rust 严格检查与单元测试（与 CI 保持一致）
cd src-tauri && RUSTFLAGS="-D warnings" cargo check --locked --all-targets && cargo test --locked

# 本地开发模式
pnpm tauri dev

# 构建便携发布可执行文件（启用 custom-protocol 嵌入 dist）
pnpm tauri build --no-bundle

# 完整打包（含安装包）
pnpm tauri build
```

### 注意事项

- **发布构建**：必须通过 `pnpm tauri build` / `pnpm tauri build --no-bundle` 构建，确保 `custom-protocol` 特性生效并将 `dist/` 嵌入二进制；同时保持 `package.json` 中 `@tauri-apps/*` 与 `src-tauri/Cargo.toml` 对应 crate 的 minor 版本对齐。
- **跨平台兼容**：GitHub Actions CI（[ci.yml](.github/workflows/ci.yml)）在 `windows-latest`、`macos-latest`、`ubuntu-latest` 三端并行运行 `pnpm build` 与 `cargo test`；Rust 路径逻辑与单元测试统一使用 `PathBuf`，不硬编码平台路径分隔符。
- **Windows 工具链说明**：在 Windows 上运行 `cargo test` 或 `pnpm tauri build` 请使用 `x86_64-pc-windows-msvc` 工具链（与 CI 一致），避免 `windows-gnu` 下 `--lib` 单测缺少 ComCtl32 v6 清单导致 `TaskDialogIndirect` 报 `0xc0000139`。
- **Windows 本地测试清理**：在非交互式终端完成构建或自动化验证后，务必清理所有由终端启动的 `multigravity-desktop.exe` 测试进程，避免后台残留进程占用单实例互斥锁或 WebView2 目录锁导致手动启动被拦截。
