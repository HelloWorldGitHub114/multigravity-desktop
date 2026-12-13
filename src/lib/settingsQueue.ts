import { desktopApi } from "./api";
import type { AppPreferences, EnvSettings, EnvSettingsPatch } from "./types";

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

/**
 * 应用级设置持久化队列（生命周期高于设置页签）：
 * 1. 串行化 .env 局部补丁与桌面端偏好保存，避免并发覆盖或乱序回写；
 * 2. 保存失败时完整保留失败补丁与后续排队修改，暴露明确重试入口；
 * 3. 防抖草稿同步暂存至 Rust 内存，确保托盘退出与 macOS Cmd+Q 均能落盘不丢失。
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
  private envDraftSeq = 0;
  private envSaveState: SaveState = "idle";
  private envError: string | null = null;

  private prefsTimer: number | null = null;
  private debouncedPrefs: AppPreferences | null = null;
  private inFlightPrefs: AppPreferences | null = null;
  private pendingPrefs: AppPreferences | null = null;
  private failedPrefs: AppPreferences | null = null;
  private prefsSaving = false;
  private prefsLoopPromise: Promise<void> = Promise.resolve();
  private prefsDraftSeq = 0;
  private prefsSaveState: SaveState = "idle";
  private prefsError: string | null = null;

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
      this.debouncedPort !== null ||
      Object.keys(this.debouncedEnvPatch).length > 0 ||
      this.debouncedPrefs !== null
    );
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

  private syncStagedEnv() {
    this.envDraftSeq += 1;
    const seq = this.envDraftSeq;
    const patch = this.buildUnsavedEnvPatch();
    void desktopApi.stagePendingEnv(seq, patch).catch(() => {});
  }

  private syncStagedPrefs() {
    const unsaved =
      this.debouncedPrefs ?? this.pendingPrefs ?? this.inFlightPrefs ?? this.failedPrefs;
    void desktopApi.stagePendingPrefs(this.prefsDraftSeq, unsaved).catch(() => {});
  }

  scheduleEnvPatch(patch: EnvSettingsPatch, debounceMs = 0) {
    if (debounceMs > 0) {
      this.debouncedEnvPatch = { ...this.debouncedEnvPatch, ...patch };
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
      }
      this.syncStagedEnv();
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
      this.syncStagedEnv();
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
      this.syncStagedEnv();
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
    this.syncStagedEnv();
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
          const batchSeq = this.envDraftSeq;
          try {
            const saved = await desktopApi.saveEnvSettings(current, batchSeq);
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
            this.syncStagedEnv();
            this.emit();
            throw err;
          }
        }
        this.envSaveState = "saved";
        this.envError = null;
        this.syncStagedEnv();
        this.emit();
      } finally {
        this.envSaving = false;
      }
    })();

    this.envLoopPromise = loop;
    return loop;
  }

  schedulePrefs(next: AppPreferences, debounceMs = 0) {
    this.prefsDraftSeq += 1;
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPrefs = next;
      this.syncStagedPrefs();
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
    this.syncStagedPrefs();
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
          const reqSeq = this.prefsDraftSeq;
          try {
            const saved = await desktopApi.saveAppPreferences(current, reqSeq);
            this.inFlightPrefs = null;
            const isLatest =
              this.prefsDraftSeq === reqSeq &&
              this.pendingPrefs === null &&
              this.debouncedPrefs === null;
            this.callbacks.onPrefsSaved(saved, isLatest);
          } catch (err) {
            this.inFlightPrefs = null;
            this.failedPrefs = this.pendingPrefs ?? current;
            this.pendingPrefs = null;
            this.prefsSaveState = "error";
            this.prefsError = String(err);
            this.syncStagedPrefs();
            this.emit();
            throw err;
          }
        }
        this.prefsSaveState = "saved";
        this.prefsError = null;
        this.syncStagedPrefs();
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

  /** 关闭窗口前完整排空防抖草稿与在途保存任务（含失败传播） */
  async drainAll(): Promise<void> {
    this.flushDebouncedToQueue();
    const promises: Promise<void>[] = [];
    if (this.envSaving || this.pendingEnvPatch) {
      promises.push(this.envLoopPromise);
    } else if (this.failedEnvPatch) {
      promises.push(this.retryEnvSave());
    }
    if (this.prefsSaving || this.pendingPrefs) {
      promises.push(this.prefsLoopPromise);
    } else if (this.failedPrefs) {
      promises.push(this.retryPrefsSave());
    }
    if (promises.length > 0) {
      await Promise.all(promises);
    }
  }
}
