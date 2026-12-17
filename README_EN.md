# Multigravity Desktop

[简体中文](README.md) | **English**

An open-source community companion desktop app for the official [Multigravity (`mgy`)](https://github.com/GHSaiMo/antigravity-mobile) local gateway, built with **Tauri v2 (Rust + React + TypeScript)**.

Skip opening terminal windows and editing `.env` files by hand — launch once to keep the official `mgy` gateway in your system tray, with login autostart, live status overview, high-DPI QR pairing, device revocation, safe `.env` editing, live sanitized logs, and one-click updates in a single clean window.

> This project is a community desktop shell that reuses the official [GHSaiMo/antigravity-mobile](https://github.com/GHSaiMo/antigravity-mobile) `mgy` binary and its CLI v1 `--json` contract without altering gateway core logic or taking over `~/.multigravity`.

## Screenshots

| Light Mode | Dark Mode |
| :---: | :---: |
| ![Light Overview](docs/preview-light.png) | ![Dark Overview](docs/preview-dark.png) |

## Key Features

- **System Tray Resident & Silent Hosting**: Launches the official `mgy` binary without console windows; closing the window destroys the WebView to keep idle memory low while staying in the tray, and quitting cleanly stops the managed gateway.
- **Full CLI v1 `--json` Contract Integration**: Supports all 7 capabilities (`envelope.v1`, `version.v1`, `status.v1`, `stop.v1`, `pair.v1`, `devices.v1`, `update.v1`) with automatic fallback and upgrade guidance for older `mgy` versions.
- **Single-Ownership Conflict Protection**: Detects external `mgy` processes or OS background services already bound to the port, offering one-click takeover (`mgy stop --json`) or in-app service uninstallation.
- **Overview & Multi-Endpoint Access**: Inspect local gateway, upstream Antigravity connection, E2EE status, and paired device count; copy or open local, relay, and multi-NIC LAN URLs; reveal the `mgy` binary, data directory, or `.env` file in your file manager.
- **In-Memory QR Pairing & Live Confirmation**: Generates crisp one-time QR codes in memory via `mgy pair --json` and waits for mobile confirmation (`mgy pair --wait-session`), automatically canceling stale waits on refresh or navigation.
- **Online & Offline Device Management**: View authorized devices and revoke individual or all devices whether the gateway is running or stopped.
- **Zero-Install Official `mgy` Downloader & Updates**: Download the official `mgy` release directly inside the app with mandatory SHA-256 verification (stored beside the exe on writable Windows directories, or in `~/.multigravity/bin` on read-only paths, macOS, and Linux). Standalone installs support one-click in-app updates; Winget / Homebrew installs show the exact upgrade command.
- **Desktop Self-Updater**: Automatic (6-hour cache) and manual release checks; Windows Installer runs the SHA-256-verified setup executable, Windows Portable performs in-place hot-swap with auto-restart, and macOS / Linux show update notices with direct links.
- **Network Proxy & GitHub Mirror Support**: Built-in **Direct / System / Custom** proxy modes (auto-detecting environment variables and Windows system proxy) plus optional GitHub mirror acceleration prefixes, with SHA-256 verification and host allowlists strictly enforced.
- **Live Sanitized Logs, Safe `.env` Editing & Interface Languages**: Stream gateway logs with level filters, search, auto-pause on scroll, and sanitized copy; edit whitelisted `.env` settings atomically while preserving comments and custom keys; choose from 20 interface and tray languages. The app follows your system language by default and loads the selected translation offline. Themes include System, Light and Dark.

## Quick Start

1. Download the package for your platform from [Releases](https://github.com/HelloWorldGitHub114/multigravity-desktop/releases/latest).
2. If you already have the official [`mgy`](https://github.com/GHSaiMo/antigravity-mobile/releases/latest) installed (standalone, Winget, or Homebrew; `v1.3.3+` recommended), the app automatically detects it from the app folder, `PATH`, and common install locations. Otherwise, click **Download Official mgy** in the app to fetch and verify it automatically, or set a custom path under **Settings → mgy Binary Path**.

### Choose a package

| Platform | Download | Install and launch |
| --- | --- | --- |
| Windows x64 | `windows-x64-setup.exe` | Run the installer, then open the app from Start. For portable use, extract `windows-x64-portable.zip` and launch the executable. |
| macOS Apple Silicon | `macos-arm64.dmg` | Open the disk image, drag the app to Applications, then launch it from there. |
| Ubuntu / Debian x64 | `linux-amd64.deb` | Open with the software installer, install, then launch from the application menu. |
| Other Linux x64 desktops | `linux-x86_64.AppImage` | Allow execution in file properties, then double-click. Requires FUSE and the desktop’s EGL and OpenGL libraries. |

The macOS app is ad-hoc signed and has yet to go through Apple notarization. If macOS blocks the first launch, verify the download source and choose **Open Anyway** for Multigravity Desktop under **System Settings → Privacy & Security**.

Preferences live in `~/.multigravity/multigravity-desktop.json`. Both Windows builds support in-app updates. macOS and Linux link to the download page. Linux packages are built on Ubuntu 22.04. Check the assets for your chosen release.

## Development & Building

Prerequisites: Node.js 20+, `pnpm`, Rust 1.85+, and platform Tauri v2 dependencies.

```bash
pnpm install
pnpm tauri dev
```

Build release installers/bundles:

```bash
pnpm tauri build
```

Build portable executable only (without installers):

```bash
pnpm tauri build --no-bundle
```

## License

Licensed under the [MIT License](LICENSE). Icon concept and local gateway protocol belong to the upstream project [GHSaiMo/antigravity-mobile](https://github.com/GHSaiMo/antigravity-mobile).
