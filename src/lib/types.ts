export interface EndpointInfo {
  type: string;
  url: string;
}

export interface LanAddressInfo {
  interface_name: string;
  ip: string;
  url: string;
  is_virtual: boolean;
}

export interface GatewayOverview {
  mgy_path: string;
  mgy_found: boolean;
  mgy_version: string;
  install_source: string;
  capabilities: string[];
  v1_ready: boolean;
  ownership: "running_managed" | "running_external" | "stopped";
  managed_pid: number | null;
  gateway_online: boolean;
  control_endpoint_unavailable: boolean;
  running_version: string;
  gateway_id: string;
  gateway_name: string;
  e2ee_enabled: boolean;
  listen_host: string;
  effective_bind_host: string;
  listen_port: number;
  workbench_url: string;
  upstream_state: string;
  upstream_version: string;
  upstream_port: number;
  upstream_reason: string;
  endpoints: EndpointInfo[];
  lan_addresses: LanAddressInfo[];
  paired_device_count: number | null;
  trust_lan: boolean;
  saved_trust_lan: boolean;
  lan_trust_source: "runtime" | "config" | string;
  trust_lan_pending_restart: boolean;
  config_pending_restart: boolean;
  data_dir: string;
  env_path: string;
  service_installed: boolean;
  service_running: boolean;
  service_backend: string;
  service_name: string;
  warnings: string[];
}

export interface PairingSessionInfo {
  code: string;
  uri: string;
  expires_at: string;
  expires_in_seconds: number;
  session_id: string | null;
  endpoints: EndpointInfo[];
  supports_wait: boolean;
}

export interface PairedDeviceSummary {
  device_id: string;
  device_name: string;
  platform: string;
  paired_at: string;
  e2ee_ready: boolean;
}

export type PairWaitStatus =
  | "paired"
  | "expired"
  | "timeout"
  | "failed"
  | "gateway_offline"
  | "cancelled";

export interface PairWaitResult {
  status: PairWaitStatus;
  device: PairedDeviceSummary | null;
  message: string;
}

export interface PairedDeviceView {
  id: string;
  name: string;
  platform: string;
  created_at: string;
  last_seen_at: string;
  last_seen_ip: string;
  e2ee_ready: boolean;
}

export interface DevicesListView {
  source: "online" | "offline";
  devices: PairedDeviceView[];
  warnings: string[];
}

export interface RevokeDeviceFailure {
  device_id: string;
  error: string;
}

export interface RevokeDevicesResult {
  revoked_count: number;
  failed: RevokeDeviceFailure[];
}

export interface ServiceUninstallView {
  backend: string;
  name: string;
  removed: boolean;
  was_installed: boolean;
}

export interface LogEntry {
  seq: number;
  timestamp: string;
  stream: string;
  level: string;
  message: string;
}

export interface EnvSettings {
  env_path: string;
  port: number;
  default_port: number;
  port_is_explicit: boolean;
  host: string;
  enable_ipv6: boolean;
  trust_lan: boolean;
  log_level: string;
  quota_alert_enabled: boolean;
  apns_enabled: boolean;
  live_activity_push_enabled: boolean;
}

export type EnvSettingsPatch = Partial<Omit<EnvSettings, "env_path">>;

export type ProxyMode = "system" | "direct" | "custom";
export const languageNames = {
  "zh-CN": "简体中文",
  "zh-Hant": "繁體中文",
  "en": "English",
  "ja": "日本語",
  "tr": "Türkçe",
  "vi": "Tiếng Việt",
  "ko": "한국어",
  "pt-BR": "Português (Brasil)",
  "ru": "Русский",
  "es": "Español",
  "de": "Deutsch",
  "fr": "Français",
  "id": "Bahasa Indonesia",
  "th": "ไทย",
  "it": "Italiano",
  "pl": "Polski",
  "ar": "العربية",
  "uk": "Українська",
  "he": "עברית",
  "ms": "Bahasa Melayu",
} as const;
export type Locale = keyof typeof languageNames;
export type LanguageMode = "system" | Locale;

export interface AppPreferences {
  mgy_path: string | null;
  custom_data_dir: string | null;
  auto_start_gateway_on_launch: boolean;
  theme_mode?: "system" | "light" | "dark" | null;
  language?: LanguageMode | null;
  proxy_mode: ProxyMode;
  custom_proxy_url: string | null;
  github_mirror_url: string | null;
}

export interface StagedSettingsView {
  env_patch: EnvSettingsPatch | null;
  prefs: AppPreferences | null;
  env_error: string | null;
  prefs_error: string | null;
  quit_blocked: boolean;
}

export interface QuitBlockedPayload {
  req_id: number;
  phase: "prepare_timeout" | "native_flush_failed";
  reason: string;
}

export interface UpdateCheckView {
  check_id: number;
  current_version: string;
  latest_version: string;
  tag: string;
  release_tag: string;
  channel: string;
  up_to_date: boolean;
  update_available: boolean;
  install_source: string;
  upgrade_command: string;
  release_url: string;
  target_path: string;
  message: string;
}

export interface UpdateApplyView {
  updated: boolean;
  up_to_date: boolean;
  current_version: string;
  latest_version: string;
  checksum_verified: boolean;
  install_source: string;
  upgrade_command: string;
  gateway_running: boolean;
  running_version: string;
  service_installed: boolean;
  restart_required: boolean;
  target_path: string;
  error_code: string | null;
  message: string;
}

export interface AdoptedPrefsSnapshot {
  prefs: AppPreferences;
  window_session: number;
  write_gen: number;
  stage_gen: number;
}

export interface ActiveOpsView {
  installing_mgy: boolean;
  updating_mgy: boolean;
  updating_desktop: boolean;
  last_adopted_prefs: AdoptedPrefsSnapshot | null;
  last_cancelled_desktop_quit: QuitBlockedPayload | null;
}

export interface MgyInstallView {
  installed_version: string;
  target_path: string;
  release_tag: string;
  checksum_verified: boolean;
  adopted_prefs: AppPreferences;
  adopted_window_session: number;
  adopted_prefs_write_gen: number;
  adopted_prefs_stage_gen: number;
  message: string;
}

export type DesktopInstallMode =
  | "windows_installer"
  | "windows_portable"
  | "macos_bundle"
  | "linux_source"
  | "dev";

export interface DesktopUpdateCheckView {
  check_id: number;
  current_version: string;
  latest_version: string;
  release_tag: string;
  up_to_date: boolean;
  update_available: boolean;
  install_mode: DesktopInstallMode | string;
  can_self_update: boolean;
  release_url: string;
  release_notes: string;
  checked_at_ms: number;
  message: string;
}

export interface DownloadProgressPayload {
  kind: "mgy" | "desktop" | string;
  phase: "fetching_meta" | "downloading" | "verifying" | "extracting" | string;
  downloaded_bytes: number;
  total_bytes: number | null;
}

export interface DesktopUpdateApplyView {
  started: boolean;
  install_mode: string;
  target_version: string;
  checksum_verified: boolean;
  error_code: string | null;
  message: string;
}
