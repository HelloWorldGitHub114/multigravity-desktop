# Multigravity Desktop

A lightweight, open-source companion desktop client for [Multigravity (`mgy`)](https://github.com/GHSaiMo/antigravity-mobile), built with **Tauri v2 (Rust + TypeScript)**.

## Features

- **System Tray & Windowless Gateway Management**: Runs official `mgy` cleanly in the background with no console window; click close to minimize to tray, and exit cleanly stops the managed child process.
- **Single-Ownership Conflict Protection**: Detects existing external `mgy` processes or background services and offers a user-confirmed one-click takeover to prevent dual-instance split-brain.
- **Live Overview**: Displays local gateway status, upstream Antigravity connection, E2EE status, and one-click copy/open for LAN & Relay endpoints.
- **Crisp QR Pairing**: Renders high-resolution vector pairing QR codes in memory with live countdowns and rate-limit feedback.
- **Device Management**: View paired devices and revoke access online.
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
