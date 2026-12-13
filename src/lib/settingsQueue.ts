import { desktopApi } from "./api";
import type {
  AppPreferences,
  EnvSettings,
  EnvSettingsPatch,
  StagedSettingsView,
} from "./types";

export type SaveState = "idle" | "saving" | "saved" | "error";

export interface SettingsQueueSnapshot {
  envSaveState: SaveState;
  prefsSaveState: SaveState;
  envError: string | null;
  prefsError: string | null;
  hasFailedEnv: boolean;
  hasFailedPrefs: boolean;
}

interface Callbacks {
  onEnvSaved: (saved: EnvSettings) => void;
  onPrefsSaved: (saved: AppPreferences, isLatest: boolean) => void;
}

const EMPTY_STAGED: StagedSettingsView = {
  env_patch: null,
  prefs: null,
  env_error: null,
  prefs_error: null,
  quit_blocked: false,
};

/**
 * 应用级设置持久化队列（生命周期高于设置页签）：
 * 1. 串行化 .env 局部补丁与桌面端偏好保存，避免并发覆盖或乱序回写；
 * 2. 保存失败时完整保留失败补丁与后续排队修改，并在窗口重开或切页时从 Rust 暂存区无损恢复；
 * 3. 与 Rust 侧逐字段确认协议协同，确保单字段落盘绝不误清另一字段的防抖草稿。
 */
export class SettingsSaveQueue {
  private envTimer: number | null = null;
  private portTimer: number | null = null;
  private debouncedEnvPatch: EnvSettingsPatch = {};
  private debouncedPort: number | null = null;
  private inFlightEnvPatch: EnvSettingsPatch | null = null;
  private pendingEnvPatch: EnvSettingsPatch | null = null;
  private failedEnvPatch: EnvSettingsPatch | null = null;
  private envSaving = false;
  private envLoopPromise: Promise<void> = Promise.resolve();
  private envSaveState: SaveState = "idle";
  private envError: string | null = null;
  private stageEnvChain: Promise<void> = Promise.resolve();

  private prefsTimer: number | null = null;
  private debouncedPrefs: AppPreferences | null = null;
  private inFlightPrefs: AppPreferences | null = null;
  private pendingPrefs: AppPreferences | null = null;
  private failedPrefs: AppPreferences | null = null;
  private prefsSaving = false;
  private prefsLoopPromise: Promise<void> = Promise.resolve();
  private prefsWriteGen = 0;
  private prefsSaveState: SaveState = "idle";
  private prefsError: string | null = null;
  private stagePrefsChain: Promise<void> = Promise.resolve();

  private hydratePromise: Promise<StagedSettingsView> | null = null;
  private listeners = new Set<() => void>();
  private callbacks: Callbacks;

  constructor(callbacks: Callbacks) {
    this.callbacks = callbacks;
  }

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  }

  getSnapshot(): SettingsQueueSnapshot {
    return {
      envSaveState: this.envSaveState,
      prefsSaveState: this.prefsSaveState,
      envError: this.envError,
      prefsError: this.prefsError,
      hasFailedEnv: this.failedEnvPatch !== null,
      hasFailedPrefs: this.failedPrefs !== null,
    };
  }

  hasPendingWork(): boolean {
    return (
      this.envSaving ||
      this.prefsSaving ||
      this.envTimer !== null ||
      this.portTimer !== null ||
      this.prefsTimer !== null ||
      this.pendingEnvPatch !== null ||
      this.pendingPrefs !== null ||
      this.failedEnvPatch !== null ||
      this.failedPrefs !== null ||
      this.debouncedPort !== null ||
      Object.keys(this.debouncedEnvPatch).length > 0 ||
      this.debouncedPrefs !== null
    );
  }

  getUnsavedEnvPatch(): EnvSettingsPatch | null {
    return this.buildUnsavedEnvPatch();
  }

  getUnsavedPrefs(): AppPreferences | null {
    return (
      this.debouncedPrefs ??
      this.pendingPrefs ??
      this.inFlightPrefs ??
      this.failedPrefs
    );
  }

  /** 窗口首次挂载时从 Rust 暂存区拉取未落盘/失败草稿（同一窗口只初始化一次） */
  ensureHydrated(): Promise<StagedSettingsView> {
    if (!this.hydratePromise) {
      this.hydratePromise = this.pullAndMergeStaged();
    }
    return this.hydratePromise;
  }

  /** 收到原生退出受阻事件时刷新 Rust 暂存草稿与最新错误原因 */
  refreshFromStaged(): Promise<StagedSettingsView> {
    const p = this.pullAndMergeStaged();
    this.hydratePromise = p;
    return p;
  }

  private async pullAndMergeStaged(): Promise<StagedSettingsView> {
    try {
      const staged = await desktopApi.getStagedSettings();
      this.mergeStagedFromNative(staged);
      return staged;
    } catch {
      return EMPTY_STAGED;
    }
  }

  private mergeStagedFromNative(staged: StagedSettingsView) {
    let changed = false;
    if (staged.env_patch && Object.keys(staged.env_patch).length > 0) {
      const merged: EnvSettingsPatch = {
        ...staged.env_patch,
        ...(this.failedEnvPatch ?? {}),
      };
      this.failedEnvPatch = merged;
      if (staged.env_error) {
        this.envError = staged.env_error;
        this.envSaveState = "error";
      } else if (this.envSaveState === "idle") {
        this.envError = "上次有尚未保存的 .env 配置草稿，请重试保存。";
        this.envSaveState = "error";
      }
      changed = true;
    } else if (staged.env_error && !this.envError) {
      this.envError = staged.env_error;
      this.envSaveState = "error";
      changed = true;
    }

    if (staged.prefs && this.getUnsavedPrefs() === null) {
      this.failedPrefs = staged.prefs;
      if (staged.prefs_error) {
        this.prefsError = staged.prefs_error;
        this.prefsSaveState = "error";
      } else if (this.prefsSaveState === "idle") {
        this.prefsError = "上次有尚未保存的桌面端偏好草稿，请重试保存。";
        this.prefsSaveState = "error";
      }
      changed = true;
    } else if (staged.prefs_error && !this.prefsError) {
      this.prefsError = staged.prefs_error;
      this.prefsSaveState = "error";
      changed = true;
    }

    if (changed) {
      this.emit();
    }
  }

  async discardFailedDrafts(): Promise<void> {
    this.failedEnvPatch = null;
    this.failedPrefs = null;
    this.envError = null;
    this.prefsError = null;
    if (!this.envSaving) {
      this.envSaveState = "idle";
    }
    if (!this.prefsSaving) {
      this.prefsSaveState = "idle";
    }
    this.emit();
    if (!this.hasPendingWork()) {
      await desktopApi.discardStagedSettings().catch(() => {});
    } else {
      await this.syncStagedNow();
    }
  }

  private emit() {
    for (const fn of this.listeners) fn();
  }

  private buildUnsavedEnvPatch(): EnvSettingsPatch | null {
    const merged: EnvSettingsPatch = {
      ...(this.failedEnvPatch ?? {}),
      ...(this.inFlightEnvPatch ?? {}),
      ...(this.pendingEnvPatch ?? {}),
      ...this.debouncedEnvPatch,
    };
    if (this.debouncedPort !== null) {
      merged.port = this.debouncedPort;
    }
    return Object.keys(merged).length > 0 ? merged : null;
  }

  private syncStagedEnv(): Promise<void> {
    const patch = this.buildUnsavedEnvPatch();
    this.stageEnvChain = this.stageEnvChain
      .then(() => desktopApi.stagePendingEnv(patch))
      .catch(() => {});
    return this.stageEnvChain;
  }

  private syncStagedPrefs(): Promise<void> {
    const unsaved = this.getUnsavedPrefs();
    this.stagePrefsChain = this.stagePrefsChain
      .then(() => desktopApi.stagePendingPrefs(unsaved))
      .catch(() => {});
    return this.stagePrefsChain;
  }

  /** 显式同步并等待 Rust 侧确认当前全部未落盘草稿（窗口关闭销毁前必须等待完成） */
  async syncStagedNow(): Promise<void> {
    await Promise.allSettled([this.syncStagedEnv(), this.syncStagedPrefs()]);
  }

  scheduleEnvPatch(patch: EnvSettingsPatch, debounceMs = 0) {
    if (debounceMs > 0) {
      this.debouncedEnvPatch = { ...this.debouncedEnvPatch, ...patch };
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
      }
      void this.syncStagedEnv();
      this.envTimer = window.setTimeout(() => {
        this.envTimer = null;
        const queued = this.debouncedEnvPatch;
        this.debouncedEnvPatch = {};
        if (Object.keys(queued).length > 0) {
          void this.enqueueEnvPatch(queued).catch(() => {});
        }
      }, debounceMs);
    } else {
      const merged: EnvSettingsPatch = {
        ...this.debouncedEnvPatch,
        ...patch,
      };
      this.debouncedEnvPatch = {};
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
        this.envTimer = null;
      }
      void this.enqueueEnvPatch(merged).catch(() => {});
    }
  }

  schedulePort(port: number, debounceMs = 450) {
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPort = port;
      void this.syncStagedEnv();
      this.portTimer = window.setTimeout(() => {
        this.portTimer = null;
        const p = this.debouncedPort;
        this.debouncedPort = null;
        if (p !== null) {
          void this.enqueueEnvPatch({ port: p }).catch(() => {});
        }
      }, debounceMs);
    } else {
      this.debouncedPort = null;
      void this.enqueueEnvPatch({ port }).catch(() => {});
    }
  }

  cancelDebouncedPort() {
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (this.debouncedPort !== null) {
      this.debouncedPort = null;
      void this.syncStagedEnv();
    }
  }

  hasDebouncedPort(): boolean {
    return this.portTimer !== null || this.debouncedPort !== null;
  }

  hasDebouncedEnv(): boolean {
    return this.envTimer !== null || Object.keys(this.debouncedEnvPatch).length > 0;
  }

  hasDebouncedPrefs(): boolean {
    return this.prefsTimer !== null || this.debouncedPrefs !== null;
  }

  retryEnvSave(): Promise<void> {
    if (!this.failedEnvPatch) return this.envLoopPromise;
    const retryPatch = this.failedEnvPatch;
    this.failedEnvPatch = null;
    return this.enqueueEnvPatch(retryPatch);
  }

  private enqueueEnvPatch(patch: EnvSettingsPatch): Promise<void> {
    const merged: EnvSettingsPatch = {
      ...(this.failedEnvPatch ?? {}),
      ...(this.pendingEnvPatch ?? {}),
      ...patch,
    };
    this.failedEnvPatch = null;
    this.pendingEnvPatch = merged;
    void this.syncStagedEnv();
    if (this.envSaving) {
      return this.envLoopPromise;
    }
    return this.startEnvLoop();
  }

  private startEnvLoop(): Promise<void> {
    this.envSaving = true;
    this.envSaveState = "saving";
    this.envError = null;
    this.emit();

    const loop = (async () => {
      try {
        while (this.pendingEnvPatch) {
          const current = this.pendingEnvPatch;
          this.pendingEnvPatch = null;
          this.inFlightEnvPatch = current;
          try {
            const saved = await desktopApi.saveEnvSettings(current);
            this.inFlightEnvPatch = null;
            this.callbacks.onEnvSaved(saved);
          } catch (err) {
            this.inFlightEnvPatch = null;
            // 保留失败补丁与请求期间新排队的修改，绝不丢弃未落盘改动
            this.failedEnvPatch = {
              ...current,
              ...(this.pendingEnvPatch ?? {}),
            };
            this.pendingEnvPatch = null;
            this.envSaveState = "error";
            this.envError = String(err);
            void this.syncStagedEnv();
            this.emit();
            throw err;
          }
        }
        this.envSaveState = "saved";
        this.envError = null;
        void this.syncStagedEnv();
        this.emit();
      } finally {
        this.envSaving = false;
      }
    })();

    this.envLoopPromise = loop;
    return loop;
  }

  schedulePrefs(next: AppPreferences, debounceMs = 0) {
    this.prefsWriteGen += 1;
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPrefs = next;
      void this.syncStagedPrefs();
      this.prefsTimer = window.setTimeout(() => {
        this.prefsTimer = null;
        const queued = this.debouncedPrefs;
        this.debouncedPrefs = null;
        if (queued) {
          void this.enqueuePrefs(queued).catch(() => {});
        }
      }, debounceMs);
    } else {
      this.debouncedPrefs = null;
      void this.enqueuePrefs(next).catch(() => {});
    }
  }

  retryPrefsSave(): Promise<void> {
    if (!this.failedPrefs) return this.prefsLoopPromise;
    const retry = this.failedPrefs;
    this.failedPrefs = null;
    return this.enqueuePrefs(retry);
  }

  private enqueuePrefs(target: AppPreferences): Promise<void> {
    this.failedPrefs = null;
    this.pendingPrefs = target;
    void this.syncStagedPrefs();
    if (this.prefsSaving) {
      return this.prefsLoopPromise;
    }
    return this.startPrefsLoop();
  }

  private startPrefsLoop(): Promise<void> {
    this.prefsSaving = true;
    this.prefsSaveState = "saving";
    this.prefsError = null;
    this.emit();

    const loop = (async () => {
      try {
        while (this.pendingPrefs) {
          const current = this.pendingPrefs;
          this.pendingPrefs = null;
          this.inFlightPrefs = current;
          const reqGen = this.prefsWriteGen;
          try {
            const saved = await desktopApi.saveAppPreferences(current);
            this.inFlightPrefs = null;
            const isLatest =
              this.prefsWriteGen === reqGen &&
              this.pendingPrefs === null &&
              this.debouncedPrefs === null;
            this.callbacks.onPrefsSaved(saved, isLatest);
          } catch (err) {
            this.inFlightPrefs = null;
            this.failedPrefs = this.pendingPrefs ?? current;
            this.pendingPrefs = null;
            this.prefsSaveState = "error";
            this.prefsError = String(err);
            void this.syncStagedPrefs();
            this.emit();
            throw err;
          }
        }
        this.prefsSaveState = "saved";
        this.prefsError = null;
        void this.syncStagedPrefs();
        this.emit();
      } finally {
        this.prefsSaving = false;
      }
    })();

    this.prefsLoopPromise = loop;
    return loop;
  }

  /** 切页卸载时将防抖中的草稿立即转入同一串行队列，不绕过队列也不解除关闭落盘保护 */
  flushDebouncedToQueue() {
    const patch: EnvSettingsPatch = { ...this.debouncedEnvPatch };
    this.debouncedEnvPatch = {};
    if (this.envTimer !== null) {
      window.clearTimeout(this.envTimer);
      this.envTimer = null;
    }
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (this.debouncedPort !== null) {
      patch.port = this.debouncedPort;
      this.debouncedPort = null;
    }
    if (Object.keys(patch).length > 0) {
      void this.enqueueEnvPatch(patch).catch(() => {});
    }

    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (this.debouncedPrefs) {
      const p = this.debouncedPrefs;
      this.debouncedPrefs = null;
      void this.enqueuePrefs(p).catch(() => {});
    }
  }

  /** 关闭窗口前完整排空两条队列（allSettled 绝不因单路失败提前放行）并确认 Rust 侧已接管剩余草稿 */
  async drainAll(): Promise<void> {
    let retriedEnv = false;
    let retriedPrefs = false;

    for (let round = 0; round < 6; round += 1) {
      this.flushDebouncedToQueue();
      const promises: Promise<void>[] = [];
      if (this.envSaving || this.pendingEnvPatch) {
        promises.push(this.envLoopPromise);
      } else if (this.failedEnvPatch && !retriedEnv) {
        retriedEnv = true;
        promises.push(this.retryEnvSave());
      }

      if (this.prefsSaving || this.pendingPrefs) {
        promises.push(this.prefsLoopPromise);
      } else if (this.failedPrefs && !retriedPrefs) {
        retriedPrefs = true;
        promises.push(this.retryPrefsSave());
      }

      if (promises.length === 0) {
        break;
      }
      await Promise.allSettled(promises);

      const hasMoreActive =
        this.envSaving ||
        this.prefsSaving ||
        this.pendingEnvPatch !== null ||
        this.pendingPrefs !== null ||
        this.hasDebouncedEnv() ||
        this.hasDebouncedPort() ||
        this.hasDebouncedPrefs();
      if (!hasMoreActive) {
        break;
      }
    }

    await this.syncStagedNow();
  }
}
