"""在独立的 GitHub 托管机器上，验证发布包首次启动和 WebView 到 Rust 的通信。"""

import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import time
import zipfile


def run(*args, **kwargs):
    kwargs.setdefault("timeout", 180)
    return subprocess.run(args, check=True, **kwargs)


def install(kind, work):
    assets = Path("release-assets").resolve()
    if kind == "setup":
        installer, = assets.glob("*-setup.exe")
        run(installer, "/S", f"/D={work}")
        return work / "multigravity-desktop.exe"
    if kind == "portable":
        archive, = assets.glob("*-portable.zip")
        with zipfile.ZipFile(archive) as package:
            package.extractall(work)
        return work / "multigravity-desktop.exe"
    if kind == "dmg":
        dmg, = assets.glob("*.dmg")
        mount = work / "volume"
        bundle = work / "Multigravity Desktop.app"
        run("hdiutil", "attach", dmg, "-readonly", "-nobrowse", "-mountpoint", mount)
        try:
            if os.readlink(mount / "Applications") != "/Applications":
                raise RuntimeError("Invalid Applications shortcut")
            run("ditto", mount / bundle.name, bundle)
        finally:
            run("hdiutil", "detach", mount)
        run("codesign", "--verify", "--deep", "--strict", "--verbose=2", bundle)
        info = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())
        if not (bundle / "Contents/MacOS" / info["CFBundleExecutable"]).is_file():
            raise RuntimeError("Missing executable in the installed app")
        return bundle
    if kind == "deb":
        deb, = assets.glob("*.deb")
        run("sudo", "apt-get", "install", "-y", deb)
        return Path("/usr/bin/multigravity-desktop")
    if kind == "appimage":
        appimage, = assets.glob("*.AppImage")
        appimage.chmod(0o755)
        # 虚拟机可能未挂载 FUSE，使用 AppImage 自带的解包入口。
        run(appimage, "--appimage-extract", cwd=work, stdout=subprocess.DEVNULL)
        return work / "squashfs-root/AppRun"
    raise ValueError(kind)


def capture_window(pid, image, bundle):
    if sys.platform == "linux":
        result = run("xdotool", "search", "--onlyvisible", "--name",
                     "^Multigravity Desktop$", capture_output=True, text=True)
        window = result.stdout.splitlines()[0]
        run("import", "-window", window, image)
        colors = run("identify", "-format", "%k", image, capture_output=True, text=True)
        if int(colors.stdout) < 16:
            raise RuntimeError("The application window appears blank")
    elif sys.platform == "darwin":
        # 只截取被测进程的主窗口。部分托管机器未授予屏幕录制权限。
        query = """
        import AppKit
        let path = URL(fileURLWithPath: ProcessInfo.processInfo.environment["CHECK_APP"]!).resolvingSymlinksInPath()
        guard let app = NSWorkspace.shared.runningApplications.first(where: {
            $0.bundleURL?.resolvingSymlinksInPath().path == path.path
        }) else { fatalError("Installed app was not launched") }
        let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as! [[String: Any]]
        guard let window = windows.first(where: {
            $0["kCGWindowOwnerPID"] as? Int == Int(app.processIdentifier)
                && $0["kCGWindowLayer"] as? Int == 0
        }) else { fatalError("No visible application window") }
        if CGPreflightScreenCaptureAccess() {
            let capture = Process()
            capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            capture.arguments = ["-x", "-o", "-l", String(window["kCGWindowNumber"] as! Int),
                                 ProcessInfo.processInfo.environment["CHECK_IMAGE"]!]
            try capture.run()
            capture.waitUntilExit()
            if capture.terminationStatus != 0 {
                print("::warning::Could not capture the app window")
            }
        } else {
            print("::warning::Screen recording permission unavailable")
        }
        guard app.terminate() else { fatalError("macOS declined the quit request") }
        """
        run("swift", "-e", query, env={
            **os.environ, "CHECK_APP": str(bundle), "CHECK_IMAGE": str(image.resolve()),
        })
    else:
        from ctypes import byref, windll, wintypes
        script = "(Get-Process -Id " + str(pid) + ").MainWindowHandle.ToInt64()"
        result = run("powershell.exe", "-NoProfile", "-Command", script,
                     capture_output=True, text=True)
        window = wintypes.HWND(int(result.stdout.strip()))
        bounds = wintypes.RECT()
        if not windll.user32.GetWindowRect(window, byref(bounds)):
            raise RuntimeError("No visible Windows application window")
        # 只截取目标窗口范围，忽略托管桌面的其他区域。
        script = """
        $ErrorActionPreference = 'Stop'
        Add-Type -AssemblyName System.Drawing
        $bitmap = [Drawing.Bitmap]::new([int]$env:CHECK_WIDTH, [int]$env:CHECK_HEIGHT)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen([int]$env:CHECK_X, [int]$env:CHECK_Y, 0, 0, $bitmap.Size)
        $bitmap.Save($env:CHECK_IMAGE, [Drawing.Imaging.ImageFormat]::Png)
        """
        run("powershell.exe", "-NoProfile", "-Command", script, env={
            **os.environ, "CHECK_IMAGE": str(image.resolve()),
            "CHECK_X": str(bounds.left), "CHECK_Y": str(bounds.top),
            "CHECK_WIDTH": str(bounds.right - bounds.left),
            "CHECK_HEIGHT": str(bounds.bottom - bounds.top),
        })


def main(kind):
    work = Path(os.environ["RUNNER_TEMP"]) / "installed"
    work.mkdir()
    prefs = Path.home() / ".multigravity/multigravity-desktop.json"
    if prefs.exists():
        raise RuntimeError("A fresh runner profile is required")
    output = Path("startup")
    output.mkdir()
    exe = install(kind, work)
    with (output / "launch.log").open("wb") as log:
        # 用 LaunchServices 打开真实应用，并通过 open -W 等待系统退出流程结束。
        launch = ["open", "-n", "-W", exe] if kind == "dmg" else [exe]
        app = subprocess.Popen(launch, stdout=log, stderr=subprocess.STDOUT)
        try:
            # 首次加载时 React 读取偏好，再通过 Tauri 写入解析后的语言模式。
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                if app.poll() is not None:
                    raise RuntimeError(f"Application exited early ({app.returncode})")
                if prefs.exists() and json.loads(prefs.read_text("utf-8")).get("language") == "system":
                    break
                time.sleep(0.25)
            else:
                raise TimeoutError("WebView did not complete first-run preferences initialization")
            time.sleep(2)
            capture_window(app.pid, output / f"{kind}.png", exe)
            if kind == "dmg":
                if app.wait(timeout=15) != 0:
                    raise RuntimeError("LaunchServices reported a failure")
            elif app.poll() is not None:
                raise RuntimeError("Application exited during window check")
            print(f"{kind} installation and first launch passed")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait()


if __name__ == "__main__":
    main(sys.argv[1])
