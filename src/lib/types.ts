export interface EndpointInfo {
  type: string;
  url: string;
}

export interface GatewayOverview {
  mgy_path: string;
  mgy_found: boolean;
  mgy_version: string;
  install_source: string;
  capabilities: string[];
  ownership: "running_managed" | "running_external" | "stopped";
  managed_pid: number | null;
  gateway_online: boolean;
  running_version: string;
  gateway_id: string;
  gateway_name: string;
  e2ee_enabled: boolean;
  listen_host: string;
  listen_port: number;
  workbench_url: string;
  upstream_state: string;
  upstream_version: string;
  upstream_port: number;
  upstream_reason: string;
  endpoints: EndpointInfo[];
  paired_device_count: number | null;
  trust_lan: boolean;
  data_dir: string;
  env_path: string;
  service_installed: boolean;
  service_running: boolean;
  warnings: string[];
}

export interface PairingSessionInfo {
  code: string;
  uri: string;
  expires_at: string;
  session_id: string | null;
  endpoints: EndpointInfo[];
}

export interface PairedDeviceView {
  id: string;
  name: string;
  platform: string;
  created_at: string;
  last_seen_at: string;
  e2ee_ready: boolean;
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
  host: string;
  enable_ipv6: boolean;
  trust_lan: boolean;
  log_level: string;
  quota_alert_enabled: boolean;
  apns_enabled: boolean;
  live_activity_push_enabled: boolean;
}

export type EnvSettingsPatch = Omit<EnvSettings, "env_path">;

export interface AppPreferences {
  mgy_path: string | null;
  custom_data_dir: string | null;
  auto_start_gateway_on_launch: boolean;
}

export interface UpdateCheckView {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  install_source: string;
  release_url: string;
  message: string;
}
