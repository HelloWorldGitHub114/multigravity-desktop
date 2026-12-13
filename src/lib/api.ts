import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import type {
  AppPreferences,
  DevicesListView,
  EnvSettings,
  EnvSettingsPatch,
  GatewayOverview,
  LogEntry,
  PairingSessionInfo,
  PairWaitResult,
  ServiceUninstallView,
  UpdateApplyView,
  UpdateCheckView,
} from "./types";

export const desktopApi = {
  getAppVersion: () => getVersion().catch(() => "0.1.0"),
  getOverview: (checkService = false) =>
    invoke<GatewayOverview>("get_overview", { checkService }),
  startGateway: () => invoke<GatewayOverview>("start_gateway"),
  stopGateway: () => invoke<GatewayOverview>("stop_gateway"),
  restartGateway: () => invoke<GatewayOverview>("restart_gateway"),
  takeoverExternalGateway: () =>
    invoke<GatewayOverview>("takeover_external_gateway"),
  uninstallOsService: () =>
    invoke<ServiceUninstallView>("uninstall_os_service"),
  createPairingSession: () =>
    invoke<PairingSessionInfo>("create_pairing_session"),
  waitPairingSession: (sessionId: string, timeoutSec: number) =>
    invoke<PairWaitResult>("wait_pairing_session", { sessionId, timeoutSec }),
  cancelPairWait: () => invoke<void>("cancel_pair_wait"),
  listDevices: () => invoke<DevicesListView>("list_devices"),
  revokeDevice: (deviceId: string) =>
    invoke<void>("revoke_device", { deviceId }),
  revokeAllDevices: () => invoke<number>("revoke_all_devices"),
  getLogs: () => invoke<LogEntry[]>("get_logs"),
  clearLogs: () => invoke<number>("clear_logs"),
  exportLogs: () => invoke<string>("export_logs"),
  getEnvSettings: () => invoke<EnvSettings>("get_env_settings"),
  saveEnvSettings: (patch: EnvSettingsPatch, draftSeq?: number) =>
    invoke<EnvSettings>("save_env_settings_cmd", {
      patch,
      draftSeq: draftSeq ?? null,
    }),
  stagePendingEnv: (seq: number, patch: EnvSettingsPatch | null) =>
    invoke<void>("stage_pending_env", { seq, patch }),
  getAppPreferences: () => invoke<AppPreferences>("get_app_preferences"),
  saveAppPreferences: (prefs: AppPreferences, draftSeq?: number) =>
    invoke<AppPreferences>("save_app_preferences_cmd", {
      prefs,
      draftSeq: draftSeq ?? null,
    }),
  stagePendingPrefs: (seq: number, prefs: AppPreferences | null) =>
    invoke<void>("stage_pending_prefs", { seq, prefs }),
  getAutostartEnabled: () => invoke<boolean>("get_autostart_enabled"),
  setAutostartEnabled: (enabled: boolean) =>
    invoke<boolean>("set_autostart_enabled", { enabled }),
  checkMgyUpdate: () => invoke<UpdateCheckView>("check_mgy_update"),
  applyMgyUpdate: (expectedPath?: string, expectedVersion?: string) =>
    invoke<UpdateApplyView>("apply_mgy_update", {
      expectedPath: expectedPath ?? null,
      expectedVersion: expectedVersion ?? null,
    }),
  stopAndApplyMgyUpdate: (expectedPath?: string, expectedVersion?: string) =>
    invoke<UpdateApplyView>("stop_and_apply_mgy_update", {
      expectedPath: expectedPath ?? null,
      expectedVersion: expectedVersion ?? null,
    }),
  revealKnownPath: (kind: "mgy" | "data_dir" | "env") =>
    invoke<void>("reveal_known_path", { kind }),
  openExternalUrl: (url: string) => openUrl(url),
  onLog: (cb: (entry: LogEntry) => void): Promise<UnlistenFn> =>
    listen<LogEntry>("mgy-log", (ev) => cb(ev.payload)),
};
