# Multigravity Desktop

A lightweight, open-source companion desktop client for [Multigravity (`mgy`)](https://github.com/GHSaiMo/antigravity-mobile), built with **Tauri v2 (Rust + TypeScript)**.

## Features

- **System Tray & Windowless Gateway Management**: Runs official `mgy` cleanly in the background with no console window; click close to destroy the WebView and stay lightweight in the tray, and exit cleanly stops the managed child process.
- **Official `mgy` v1 `--json` CLI Integration**: Consumes all seven official `mgy` v1 JSON capabilities (`envelope.v1`, `version.v1`, `status.v1`, `stop.v1`, `pair.v1`, `devices.v1`, `update.v1`) with graceful fallback for older binaries.
- **Single-Ownership Conflict Protection**: Detects existing external `mgy` processes or OS background services, supports graceful takeover via `mgy stop --json`, and lets you uninstall an installed OS service directly from the UI.
- **Live Overview**: Displays local gateway status, upstream Antigravity connection, E2EE status, and one-click copy/open for LAN & Relay endpoints.
- **Crisp QR Pairing with Live Confirmation**: Renders high-resolution pairing QR codes in memory via `mgy pair --json` and waits for scan confirmation (`mgy pair --wait-session`) with automatic cancellation on refresh or navigation.
- **Online & Offline Device Management**: View paired devices, revoke individual devices, or clear all paired devices whether the gateway is online or stopped (`mgy list/clear --json`).
- **In-App `mgy` Update Check & Apply**: Checks official releases via `mgy update --check --json`, applies standalone updates with SHA-256 verification (`mgy update --json`), or surfaces the exact upgrade command for package-managed installs (Winget / Homebrew).
- **Real-Time Logs**: Streams managed `mgy` stdout/stderr with level filtering, keyword search, pause/resume, and redacted log export.
- **Whitelist `.env` Editor**: Edit common gateway settings (port, host, IPv6, LAN policy, log level, push switches) atomically while preserving user comments and custom keys.

## Development

```bash
pnpm install
pnpm tauri dev
```

Build production binary:

```bash
pnpm tauri build
```
