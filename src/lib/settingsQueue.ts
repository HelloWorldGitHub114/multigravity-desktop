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
  getWindowSessionId: () => Promise<number>;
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

/** 归一化来自 IPC 的局部补丁，剔除 undefined 与 null 键，避免缺省字段覆盖无关表单值 */
export function normalizeEnvPatch(
  raw: EnvSettingsPatch | null | undefined,
): EnvSettingsPatch | null {
  if (!raw) return null;
  const clean: EnvSettingsPatch = {};
  if (raw.port != null) clean.port = raw.port;
  if (raw.host != null) clean.host = raw.host;
  if (raw.enable_ipv6 != null) clean.enable_ipv6 = raw.enable_ipv6;
  if (raw.trust_lan != null) clean.trust_lan = raw.trust_lan;
  if (raw.log_level != null) clean.log_level = raw.log_level;
  if (raw.quota_alert_enabled != null) {
    clean.quota_alert_enabled = raw.quota_alert_enabled;
  }
  if (raw.apns_enabled != null) clean.apns_enabled = raw.apns_enabled;
  if (raw.live_activity_push_enabled != null) {
    clean.live_activity_push_enabled = raw.live_activity_push_enabled;
  }
  return Object.keys(clean).length > 0 ? clean : null;
}

function omitPortKey(patch: EnvSettingsPatch | null): EnvSettingsPatch | null {
  if (!patch) return null;
  const next: EnvSettingsPatch = { ...patch };
  delete next.port;
  return normalizeEnvPatch(next);
}

/**
 * 应用级设置持久化队列（生命周期高于设置页签）：
 * 1. 串行化 .env 局部补丁与桌面端偏好保存，避免并发覆盖或乱序回写；
 * 2. 通过文档级会话 ID 与单调暂存代际与 Rust 侧协同，确保放弃草稿、退出准备与窗口关闭交接绝不被延迟 IPC 覆写；
 * 3. 保存失败时完整保留失败补丁与后续排队修改，并在窗口重开或切页时无损恢复。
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
  private envStageGen = 0;
  private ackedEnvStageGen = 0;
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
  private prefsStageGen = 0;
  private ackedPrefsStageGen = 0;
  private stagePrefsChain: Promise<void> = Promise.resolve();

  private frozenForQuit = false;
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
      this.debouncedPrefs !== null ||
      this.ackedEnvStageGen < this.envStageGen ||
      this.ackedPrefsStageGen < this.prefsStageGen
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

  /** 原生退出准备阶段冻结前端新编辑并停掉防抖定时器，保留全部当前草稿交由 syncStagedNow 交接给 Rust */
  freezeForQuit() {
    this.frozenForQuit = true;
    if (this.envTimer !== null) {
      window.clearTimeout(this.envTimer);
      this.envTimer = null;
    }
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
  }

  /** 退出因落盘失败被取消后解冻前端编辑，允许用户继续修复或重试 */
  unfreezeAfterQuitCancelled() {
    this.frozenForQuit = false;
  }

  /** 窗口首次挂载时从 Rust 暂存区拉取未落盘/失败草稿（同一文档只初始化一次） */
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
    const cleanPatch = normalizeEnvPatch(staged.env_patch);
    if (cleanPatch) {
      const merged: EnvSettingsPatch = {
        ...cleanPatch,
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

  /** 放弃失败草稿：仅在 Rust 明确返回成功后才提交本地清理并推进确认代际；失败时完整保留原草稿并抛出错误 */
  async discardFailedDrafts(): Promise<void> {
    this.envStageGen += 1;
    const envGen = this.envStageGen;
    this.prefsStageGen += 1;
    const prefsGen = this.prefsStageGen;

    const prevBoth = Promise.allSettled([this.stageEnvChain, this.stagePrefsChain]);

    const discardOp = prevBoth.then(async () => {
      const ws = await this.callbacks.getWindowSessionId();
      const remainingEnv = normalizeEnvPatch({
        ...(this.inFlightEnvPatch ?? {}),
        ...(this.pendingEnvPatch ?? {}),
        ...this.debouncedEnvPatch,
        ...(this.debouncedPort !== null ? { port: this.debouncedPort } : {}),
      });
      const remainingPrefs =
        this.debouncedPrefs ?? this.pendingPrefs ?? this.inFlightPrefs;

      if (remainingEnv === null && remainingPrefs === null) {
        await desktopApi.discardStagedSettings(ws, envGen, prefsGen);
      } else {
        await desktopApi.stagePendingEnv(ws, envGen, remainingEnv);
        await desktopApi.stagePendingPrefs(ws, prefsGen, remainingPrefs);
      }

      // 仅在原生 IPC 明确成功后提交本地状态清理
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
      this.ackedEnvStageGen = Math.max(this.ackedEnvStageGen, envGen);
      this.ackedPrefsStageGen = Math.max(this.ackedPrefsStageGen, prefsGen);
      this.emit();
    });

    const swallowedForChain = discardOp.catch(() => {});
    this.stageEnvChain = swallowedForChain;
    this.stagePrefsChain = swallowedForChain;
    await discardOp;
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
    return normalizeEnvPatch(merged);
  }

  private syncStagedEnv(): Promise<boolean> {
    this.envStageGen += 1;
    const myGen = this.envStageGen;
    let ok = false;
    this.stageEnvChain = this.stageEnvChain
      .catch(() => {})
      .then(async () => {
        if (myGen !== this.envStageGen) {
          return;
        }
        const ws = await this.callbacks.getWindowSessionId();
        if (myGen !== this.envStageGen) {
          return;
        }
        const patch = this.buildUnsavedEnvPatch();
        await desktopApi.stagePendingEnv(ws, myGen, patch);
        this.ackedEnvStageGen = Math.max(this.ackedEnvStageGen, myGen);
        ok = myGen === this.envStageGen;
      })
      .catch(() => {
        ok = false;
      });
    return this.stageEnvChain.then(() => ok && this.ackedEnvStageGen === this.envStageGen);
  }

  private syncStagedPrefs(): Promise<boolean> {
    this.prefsStageGen += 1;
    const myGen = this.prefsStageGen;
    let ok = false;
    this.stagePrefsChain = this.stagePrefsChain
      .catch(() => {})
      .then(async () => {
        if (myGen !== this.prefsStageGen) {
          return;
        }
        const ws = await this.callbacks.getWindowSessionId();
        if (myGen !== this.prefsStageGen) {
          return;
        }
        const unsaved = this.getUnsavedPrefs();
        await desktopApi.stagePendingPrefs(ws, myGen, unsaved);
        this.ackedPrefsStageGen = Math.max(this.ackedPrefsStageGen, myGen);
        ok = myGen === this.prefsStageGen;
      })
      .catch(() => {
        ok = false;
      });
    return this.stagePrefsChain.then(() => ok && this.ackedPrefsStageGen === this.prefsStageGen);
  }

  /** 显式同步并等待 Rust 侧确认已接管最新完整草稿；返回 true 才允许销毁窗口或提交退出 */
  async syncStagedNow(): Promise<boolean> {
    for (let round = 0; round < 4; round += 1) {
      const [envOk, prefsOk] = await Promise.all([
        this.syncStagedEnv(),
        this.syncStagedPrefs(),
      ]);
      if (
        envOk &&
        prefsOk &&
        this.ackedEnvStageGen === this.envStageGen &&
        this.ackedPrefsStageGen === this.prefsStageGen
      ) {
        return true;
      }
      if (!envOk || !prefsOk) {
        return false;
      }
    }
    return (
      this.ackedEnvStageGen === this.envStageGen &&
      this.ackedPrefsStageGen === this.prefsStageGen
    );
  }

  scheduleEnvPatch(patch: EnvSettingsPatch, debounceMs = 0) {
    if (this.frozenForQuit) return;
    const clean = normalizeEnvPatch(patch);
    if (!clean) return;
    if (debounceMs > 0) {
      this.debouncedEnvPatch = { ...this.debouncedEnvPatch, ...clean };
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
      }
      void this.syncStagedEnv();
      this.envTimer = window.setTimeout(() => {
        this.envTimer = null;
        if (this.frozenForQuit) return;
        const queued = this.debouncedEnvPatch;
        this.debouncedEnvPatch = {};
        if (Object.keys(queued).length > 0) {
          void this.enqueueEnvPatch(queued).catch(() => {});
        }
      }, debounceMs);
    } else {
      const merged: EnvSettingsPatch = {
        ...this.debouncedEnvPatch,
        ...clean,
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
    if (this.frozenForQuit) return;
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPort = port;
      void this.syncStagedEnv();
      this.portTimer = window.setTimeout(() => {
        this.portTimer = null;
        if (this.frozenForQuit) return;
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

  /** 将被用户回退的非法端口草稿从防抖、排队、失败补丁与 Rust 暂存区一并清除（保留其他无关失败字段；若有旧端口在途则补偿写入安全值） */
  reconcileRevertedPort(safePort: number) {
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    let changed = false;
    if (this.debouncedPort !== null) {
      this.debouncedPort = null;
      changed = true;
    }
    if (this.debouncedEnvPatch.port != null) {
      const nextDebounced = omitPortKey(this.debouncedEnvPatch);
      this.debouncedEnvPatch = nextDebounced ?? {};
      changed = true;
    }
    if (this.pendingEnvPatch?.port != null) {
      this.pendingEnvPatch = omitPortKey(this.pendingEnvPatch);
      changed = true;
    }
    if (this.failedEnvPatch?.port != null) {
      this.failedEnvPatch = omitPortKey(this.failedEnvPatch);
      if (this.failedEnvPatch === null && !this.envSaving) {
        this.envError = null;
        this.envSaveState = "idle";
      }
      changed = true;
    }
    if (
      this.inFlightEnvPatch?.port != null &&
      this.inFlightEnvPatch.port !== safePort &&
      !this.frozenForQuit
    ) {
      void this.enqueueEnvPatch({ port: safePort }).catch(() => {});
      return;
    }
    if (changed) {
      void this.syncStagedEnv();
      this.emit();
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
    if (this.frozenForQuit || !this.failedEnvPatch) return this.envLoopPromise;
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
    if (this.frozenForQuit) return;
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
        if (this.frozenForQuit) return;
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
    if (this.frozenForQuit || !this.failedPrefs) return this.prefsLoopPromise;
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
    if (this.frozenForQuit) return;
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

  /** 关闭窗口前完整排空两条队列（allSettled 绝不因单路失败提前放行）并要求 Rust 侧确认接管剩余草稿 */
  async drainAll(): Promise<boolean> {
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

    return this.syncStagedNow();
  }
}
