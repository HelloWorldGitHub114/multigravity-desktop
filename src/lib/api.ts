import { getVersion } from "@tauri-apps/api/app";
import { version as packageVersion } from "../../package.json";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import type {
  ActiveOpsView,
  AdoptedPrefsSnapshot,
  AppPreferences,
  DesktopUpdateApplyView,
  DesktopUpdateCheckView,
  DevicesListView,
  DownloadProgressPayload,
  EnvSettings,
  EnvSettingsPatch,
  GatewayOverview,
  LanguageMode,
  Locale,
  LogEntry,
  MgyInstallView,
  PairingSessionInfo,
  PairWaitResult,
  QuitBlockedPayload,
  RevokeDevicesResult,
  ServiceUninstallView,
  StagedSettingsView,
  UpdateApplyView,
  UpdateCheckView,
} from "./types";

export const desktopApi = {
  getAppVersion: () => getVersion().catch(() => packageVersion),
  initDocumentSession: () => invoke<number>("init_document_session"),
  ackQuitPrepare: (reqId: number) => invoke<void>("ack_quit_prepare", { reqId }),
  getOverview: (checkService = false) =>
    invoke<GatewayOverview>("get_overview", { checkService }),
  startGateway: () => invoke<GatewayOverview>("start_gateway"),
  stopGateway: () => invoke<GatewayOverview>("stop_gateway"),
  restartGateway: () => invoke<GatewayOverview>("restart_gateway"),
  takeoverExternalGateway: () =>
    invoke<GatewayOverview>("takeover_external_gateway"),
  uninstallOsService: () =>
    invoke<ServiceUninstallView>("uninstall_os_service"),
  createPairingSession: (windowSession: number, attemptId: number) =>
    invoke<PairingSessionInfo>("create_pairing_session", {
      windowSession,
      attemptId,
    }),
  waitPairingSession: (
    sessionId: string,
    timeoutSec: number,
    windowSession: number,
    attemptId: number,
  ) =>
    invoke<PairWaitResult>("wait_pairing_session", {
      sessionId,
      timeoutSec,
      windowSession,
      attemptId,
    }),
  cancelPairWait: (windowSession?: number, attemptId?: number) =>
    invoke<void>("cancel_pair_wait", {
      windowSession: windowSession ?? null,
      attemptId: attemptId ?? null,
    }),
  listDevices: () => invoke<DevicesListView>("list_devices"),
  revokeDevice: (deviceId: string) =>
    invoke<void>("revoke_device", { deviceId }),
  revokeDevices: (deviceIds: string[]) =>
    invoke<RevokeDevicesResult>("revoke_devices", { deviceIds }),
  getLogs: () => invoke<LogEntry[]>("get_logs"),
  clearLogs: () => invoke<number>("clear_logs"),
  exportLogs: () => invoke<string>("export_logs"),
  getEnvSettings: () => invoke<EnvSettings>("get_env_settings"),
  getStagedSettings: () => invoke<StagedSettingsView>("get_staged_settings"),
  discardStagedSettings: (
    windowSession: number,
    envGen: number,
    prefsGen: number,
  ) =>
    invoke<void>("discard_staged_settings", {
      windowSession,
      envGen,
      prefsGen,
    }),
  saveEnvSettings: (
    windowSession: number,
    writeGen: number,
    patch: EnvSettingsPatch,
  ) =>
    invoke<EnvSettings>("save_env_settings_cmd", {
      windowSession,
      writeGen,
      patch,
    }),
  stagePendingEnv: (
    windowSession: number,
    stageGen: number,
    patch: EnvSettingsPatch | null,
  ) => invoke<void>("stage_pending_env", { windowSession, stageGen, patch }),
  getAppPreferences: () => invoke<AppPreferences>("get_app_preferences"),
  saveAppPreferences: (
    windowSession: number,
    writeGen: number,
    prefs: AppPreferences,
  ) =>
    invoke<AppPreferences>("save_app_preferences_cmd", {
      windowSession,
      writeGen,
      prefs,
    }),
  stagePendingPrefs: (
    windowSession: number,
    stageGen: number,
    prefs: AppPreferences | null,
  ) => invoke<void>("stage_pending_prefs", { windowSession, stageGen, prefs }),
  setThemePreference: (themeMode: "system" | "light" | "dark") =>
    invoke<string>("set_theme_preference", { themeMode }),
  setLanguagePreference: (
    languageMode: LanguageMode,
    resolvedLang: Locale,
    interactive: boolean,
  ) =>
    invoke<{ language: LanguageMode; tray_error: string | null }>("set_language_preference", {
      languageMode,
      resolvedLang,
      interactive,
    }),
  getAutostartEnabled: () => invoke<boolean>("get_autostart_enabled"),
  setAutostartEnabled: (enabled: boolean) =>
    invoke<boolean>("set_autostart_enabled", { enabled }),
  checkMgyUpdate: () => invoke<UpdateCheckView>("check_mgy_update"),
  applyMgyUpdate: (
    expectedPath?: string,
    expectedVersion?: string,
    targetTag?: string,
    expectedCheckId?: number,
  ) =>
    invoke<UpdateApplyView>("apply_mgy_update", {
      expectedPath: expectedPath ?? null,
      expectedVersion: expectedVersion ?? null,
      targetTag: targetTag ?? null,
      expectedCheckId: expectedCheckId ?? null,
    }),
  stopAndApplyMgyUpdate: (
    expectedPath?: string,
    expectedVersion?: string,
    targetTag?: string,
    expectedCheckId?: number,
  ) =>
    invoke<UpdateApplyView>("stop_and_apply_mgy_update", {
      expectedPath: expectedPath ?? null,
      expectedVersion: expectedVersion ?? null,
      targetTag: targetTag ?? null,
      expectedCheckId: expectedCheckId ?? null,
    }),
  getActiveOps: () => invoke<ActiveOpsView>("get_active_ops"),
  installOfficialMgy: () => invoke<MgyInstallView>("install_official_mgy"),
  getCachedDesktopUpdate: () =>
    invoke<DesktopUpdateCheckView | null>("get_cached_desktop_update"),
  checkDesktopUpdate: (force = false) =>
    invoke<DesktopUpdateCheckView>("check_desktop_update", { force }),
  applyDesktopUpdate: (expectedCheckId: number, targetTag: string) =>
    invoke<DesktopUpdateApplyView>("apply_desktop_update", {
      expectedCheckId,
      targetTag,
    }),
  revealKnownPath: (kind: "mgy" | "data_dir" | "env") =>
    invoke<void>("reveal_known_path", { kind }),
  openExternalUrl: (url: string) => openUrl(url),
  onLog: (cb: (entry: LogEntry) => void): Promise<UnlistenFn> =>
    listen<LogEntry>("mgy-log", (ev) => cb(ev.payload)),
  onPrepareQuit: (cb: (reqId: number) => void): Promise<UnlistenFn> =>
    listen<number>("mgy-prepare-quit", (ev) => cb(ev.payload)),
  onQuitBlocked: (cb: (payload: QuitBlockedPayload) => void): Promise<UnlistenFn> =>
    listen<QuitBlockedPayload>("mgy-quit-blocked", (ev) => cb(ev.payload)),
  onOpsChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen<void>("mgy-ops-changed", () => cb()),
  onPrefsAdopted: (cb: (snap: AdoptedPrefsSnapshot) => void): Promise<UnlistenFn> =>
    listen<AdoptedPrefsSnapshot>("mgy-prefs-adopted", (ev) => cb(ev.payload)),
  onDownloadProgress: (cb: (payload: DownloadProgressPayload) => void): Promise<UnlistenFn> =>
    listen<DownloadProgressPayload>("mgy-download-progress", (ev) => cb(ev.payload)),
};
