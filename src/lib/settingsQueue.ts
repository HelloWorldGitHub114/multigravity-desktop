import { desktopApi } from "./api";
import type {
  AppPreferences,
  EnvSettings,
  EnvSettingsPatch,
  QuitBlockedPayload,
  StagedSettingsView,
} from "./types";

export type SaveState = "idle" | "saving" | "saved" | "error";

type StageSyncOutcome = "synced" | "superseded" | "error";

export interface SettingsQueueSnapshot {
  envSaveState: SaveState;
  prefsSaveState: SaveState;
  envError: string | null;
  prefsError: string | null;
  hasFailedEnv: boolean;
  hasFailedPrefs: boolean;
  frozenForQuit: boolean;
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
 * 1. 串行化 .env 局部补丁与桌面端偏好保存，每次保存与暂存均携带文档会话 ID 与单调代际；
 * 2. 强制等待 Rust 原生草稿恢复完成后才允许向上游同步暂存，防止退出或早期同步误擦未恢复草稿；
 * 3. 将放弃草稿与双路保存循环串行化并按快照代际精确绑定，避免并发编辑复活旧值或误清较新失败；
 * 4. 退出受阻解冻时将冻结防抖缓冲与 Rust 落盘结果统一对账，确保失败项可重试、可彻底放弃。
 */
export class SettingsSaveQueue {
  private envTimer: number | null = null;
  private portTimer: number | null = null;
  private debouncedEnvPatch: EnvSettingsPatch = {};
  private debouncedPort: number | null = null;
  private inFlightEnvPatch: EnvSettingsPatch | null = null;
  private pendingEnvPatch: EnvSettingsPatch | null = null;
  private failedEnvPatch: EnvSettingsPatch | null = null;
  private envFailedEpoch = 0;
  private envSaving = false;
  private envLoopPromise: Promise<void> = Promise.resolve();
  private envWriteGen = 0;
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
  private prefsFailedEpoch = 0;
  private prefsSaving = false;
  private prefsLoopPromise: Promise<void> = Promise.resolve();
  private prefsWriteGen = 0;
  private prefsSaveSeq = 0;
  private prefsSaveState: SaveState = "idle";
  private prefsError: string | null = null;
  private prefsStageGen = 0;
  private ackedPrefsStageGen = 0;
  private stagePrefsChain: Promise<void> = Promise.resolve();

  private discardInProgress: Promise<void> | null = null;
  private discardingEnvEpoch: number | null = null;
  private discardingPrefsEpoch: number | null = null;

  private frozenForQuit = false;
  private activeQuitReqId: number | null = null;
  private handedOffQuitReqId: number | null = null;
  private abortedQuitReqIds = new Set<number>();
  private hydrated = false;
  private lastHydratedView: StagedSettingsView = EMPTY_STAGED;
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
      frozenForQuit: this.frozenForQuit,
    };
  }

  isFrozenForQuit(): boolean {
    return this.frozenForQuit;
  }

  hasPendingWork(): boolean {
    return (
      this.envSaving ||
      this.prefsSaving ||
      this.discardInProgress !== null ||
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

  /** 原生退出准备阶段冻结前端新编辑并停掉防抖定时器，绑定当前退出请求 ID 并通知 UI 禁用编辑控件 */
  beginQuitPrepare(reqId: number) {
    this.frozenForQuit = true;
    this.activeQuitReqId = reqId;
    this.handedOffQuitReqId = null;
    this.clearDebounceTimersOnly();
    this.emit();
  }

  /** 仅当该请求仍是当前活跃退出准备且未被超时作废时，才允许向 Rust 发送 ackQuitPrepare */
  canAckQuitPrepare(reqId: number): boolean {
    return (
      this.frozenForQuit &&
      this.activeQuitReqId === reqId &&
      !this.abortedQuitReqIds.has(reqId)
    );
  }

  markQuitHandedOff(reqId: number) {
    if (this.activeQuitReqId === reqId && !this.abortedQuitReqIds.has(reqId)) {
      this.handedOffQuitReqId = reqId;
    }
  }

  /** 退出准备在发送 ack 之前本地失败时解冻前端编辑，并将冻结中的防抖缓冲转为显式可重试/可放弃的失败草稿 */
  cancelQuitPrepareLocally(reqId: number) {
    if (this.activeQuitReqId !== reqId) {
      return;
    }
    this.promoteFrozenDebouncedToFailed(
      "退出前同步设置草稿失败，请重试保存或放弃更改。",
    );
    this.activeQuitReqId = null;
    this.handedOffQuitReqId = null;
    this.frozenForQuit = false;
    this.emit();
  }

  freezeForQuit() {
    this.frozenForQuit = true;
    this.clearDebounceTimersOnly();
    this.emit();
  }

  private clearDebounceTimersOnly() {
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

  /** 将已停掉定时器的冻结防抖缓冲迁移到失败草稿态，避免成为无定时器的残留缓冲 */
  private promoteFrozenDebouncedToFailed(reason: string): boolean {
    let changed = false;
    const frozenEnv = normalizeEnvPatch({
      ...(this.envTimer === null ? this.debouncedEnvPatch : {}),
      ...(this.portTimer === null && this.debouncedPort !== null
        ? { port: this.debouncedPort }
        : {}),
    });
    if (this.envTimer === null && Object.keys(this.debouncedEnvPatch).length > 0) {
      this.debouncedEnvPatch = {};
      changed = true;
    }
    if (this.portTimer === null && this.debouncedPort !== null) {
      this.debouncedPort = null;
      changed = true;
    }
    if (frozenEnv) {
      this.failedEnvPatch = {
        ...(this.failedEnvPatch ?? {}),
        ...frozenEnv,
      };
      this.envFailedEpoch += 1;
      this.envError = this.envError ?? reason;
      this.envSaveState = "error";
      changed = true;
    }

    if (this.prefsTimer === null && this.debouncedPrefs !== null) {
      const frozenPrefs = this.debouncedPrefs;
      this.debouncedPrefs = null;
      this.failedPrefs = frozenPrefs;
      this.prefsFailedEpoch += 1;
      this.prefsError = this.prefsError ?? reason;
      this.prefsSaveState = "error";
      changed = true;
    }
    return changed;
  }

  /** 退出准备阶段交接失败被取消后解冻前端编辑，并将冻结中的防抖缓冲转为显式可重试/可放弃的失败草稿 */
  unfreezeAfterQuitCancelled() {
    this.promoteFrozenDebouncedToFailed(
      "退出前同步设置草稿失败，请重试保存或放弃更改。",
    );
    this.activeQuitReqId = null;
    this.handedOffQuitReqId = null;
    this.frozenForQuit = false;
    this.emit();
  }

  /** 窗口首次挂载时从 Rust 暂存区拉取未落盘/失败草稿；失败时清除缓存 Promise 以便后续操作自动重试 */
  ensureHydrated(): Promise<StagedSettingsView> {
    if (this.hydrated) {
      return Promise.resolve(this.lastHydratedView);
    }
    if (!this.hydratePromise) {
      const req = desktopApi.getStagedSettings().then(
        (staged) => {
          this.mergeStagedFromNative(staged, false);
          this.hydrated = true;
          this.lastHydratedView = staged;
          return staged;
        },
        (err) => {
          if (this.hydratePromise === req) {
            this.hydratePromise = null;
          }
          throw err;
        },
      );
      this.hydratePromise = req;
    }
    return this.hydratePromise;
  }

  /**
   * 收到原生退出受阻事件时严格按阶段与请求 ID 处置：
   * - prepare_timeout：作废迟到的握手并保留前端最新草稿，绝不用旧原生草稿覆盖用户输入；
   * - native_flush_failed：仅对已确认交接且实际执行过原生落盘的同一请求执行权威对账。
   */
  async reconcileAfterQuitBlocked(
    payload?: QuitBlockedPayload,
  ): Promise<StagedSettingsView> {
    const reqId = payload?.req_id ?? null;
    const phase = payload?.phase ?? "native_flush_failed";

    if (phase === "prepare_timeout") {
      if (reqId !== null) {
        this.abortedQuitReqIds.add(reqId);
      }
      const isActive =
        reqId === null || this.activeQuitReqId === reqId || this.frozenForQuit;
      if (isActive) {
        this.promoteFrozenDebouncedToFailed(
          payload?.reason || "前台设置草稿交接超时，已保留当前修改，请重试保存。",
        );
        this.activeQuitReqId = null;
        this.handedOffQuitReqId = null;
        this.frozenForQuit = false;
        this.emit();
        void this.syncStagedEnv();
        void this.syncStagedPrefs();
      }
      return this.lastHydratedView;
    }

    const canAuthoritativeReconcile =
      this.frozenForQuit &&
      (reqId === null || this.handedOffQuitReqId === reqId);

    try {
      const staged = await desktopApi.getStagedSettings();
      if (canAuthoritativeReconcile) {
        const hadFrozenEnv =
          Object.keys(this.debouncedEnvPatch).length > 0 ||
          this.debouncedPort !== null ||
          this.failedEnvPatch !== null;
        const hadFrozenPrefs =
          this.debouncedPrefs !== null || this.failedPrefs !== null;
        this.clearDebounceTimersOnly();
        this.debouncedEnvPatch = {};
        this.debouncedPort = null;
        this.debouncedPrefs = null;
        this.mergeStagedFromNative(staged, true);
        if (hadFrozenEnv && normalizeEnvPatch(staged.env_patch) === null) {
          void desktopApi
            .getEnvSettings()
            .then((saved) => this.callbacks.onEnvSaved(saved))
            .catch(() => {});
        }
        if (hadFrozenPrefs && staged.prefs === null) {
          void desktopApi
            .getAppPreferences()
            .then((saved) => this.callbacks.onPrefsSaved(saved, true))
            .catch(() => {});
        }
      } else {
        this.mergeStagedFromNative(staged, false);
      }
      this.hydrated = true;
      this.lastHydratedView = staged;
      this.hydratePromise = Promise.resolve(staged);
      return staged;
    } catch {
      if (canAuthoritativeReconcile) {
        this.promoteFrozenDebouncedToFailed(
          "退出时部分设置未保存，且读取原生暂存状态失败，请重试保存或放弃更改。",
        );
      }
      return EMPTY_STAGED;
    } finally {
      if (canAuthoritativeReconcile || reqId === null || this.activeQuitReqId === reqId) {
        this.activeQuitReqId = null;
        this.handedOffQuitReqId = null;
        this.frozenForQuit = false;
        this.emit();
      }
    }
  }

  /** 手动刷新 Rust 暂存草稿与最新错误原因 */
  async refreshFromStaged(): Promise<StagedSettingsView> {
    const staged = await desktopApi.getStagedSettings();
    const hasOrphanedDebounced =
      (this.envTimer === null && Object.keys(this.debouncedEnvPatch).length > 0) ||
      (this.portTimer === null && this.debouncedPort !== null) ||
      (this.prefsTimer === null && this.debouncedPrefs !== null);
    if (hasOrphanedDebounced) {
      if (this.envTimer === null) this.debouncedEnvPatch = {};
      if (this.portTimer === null) this.debouncedPort = null;
      if (this.prefsTimer === null) this.debouncedPrefs = null;
    }
    this.mergeStagedFromNative(staged, hasOrphanedDebounced);
    this.hydrated = true;
    this.lastHydratedView = staged;
    this.hydratePromise = Promise.resolve(staged);
    return staged;
  }

  private mergeStagedFromNative(
    staged: StagedSettingsView,
    authoritativeReconcile: boolean,
  ) {
    let changed = false;
    const cleanPatch = normalizeEnvPatch(staged.env_patch);
    if (cleanPatch) {
      const merged: EnvSettingsPatch = authoritativeReconcile
        ? { ...cleanPatch }
        : {
            ...cleanPatch,
            ...(this.failedEnvPatch ?? {}),
          };
      this.failedEnvPatch = merged;
      this.envFailedEpoch += 1;
      if (staged.env_error) {
        this.envError = staged.env_error;
        this.envSaveState = "error";
      } else if (authoritativeReconcile || this.envSaveState === "idle") {
        this.envError = "上次有尚未保存的 .env 配置草稿，请重试保存。";
        this.envSaveState = "error";
      }
      changed = true;
    } else if (authoritativeReconcile) {
      if (!this.envSaving && this.pendingEnvPatch === null) {
        if (this.failedEnvPatch !== null || this.envError !== null) {
          this.failedEnvPatch = null;
          this.envError = null;
          this.envSaveState = "idle";
          changed = true;
        }
      }
    } else if (staged.env_error && !this.envError) {
      this.envError = staged.env_error;
      this.envSaveState = "error";
      changed = true;
    }

    if (staged.prefs) {
      // 非权威合并时，已有的本地 failedPrefs 同样视作较新修改，绝不让旧原生草稿覆盖它
      const anyLocalUnsavedPrefs = this.getUnsavedPrefs();
      if (authoritativeReconcile || anyLocalUnsavedPrefs === null) {
        this.failedPrefs = staged.prefs;
        this.prefsFailedEpoch += 1;
        if (staged.prefs_error) {
          this.prefsError = staged.prefs_error;
          this.prefsSaveState = "error";
        } else if (authoritativeReconcile || this.prefsSaveState === "idle") {
          this.prefsError = "上次有尚未保存的桌面端偏好草稿，请重试保存。";
          this.prefsSaveState = "error";
        }
        changed = true;
      }
    } else if (authoritativeReconcile) {
      if (!this.prefsSaving && this.pendingPrefs === null) {
        if (this.failedPrefs !== null || this.prefsError !== null) {
          this.failedPrefs = null;
          this.prefsError = null;
          this.prefsSaveState = "idle";
          changed = true;
        }
      }
    } else if (staged.prefs_error && !this.prefsError) {
      this.prefsError = staged.prefs_error;
      this.prefsSaveState = "error";
      changed = true;
    }

    if (changed || authoritativeReconcile) {
      this.emit();
    }
  }

  /**
   * 放弃失败草稿：
   * 1. 与双路保存循环及暂存链严格串行化，防止并发编辑复活旧失败字段；
   * 2. 绑定本次放弃对应的失败快照代际（epoch），仅在原生 IPC 成功且快照未被较新失败替换时才清除本地失败态。
   */
  async discardFailedDrafts(): Promise<void> {
    const snapEnvEpoch = this.failedEnvPatch !== null ? this.envFailedEpoch : null;
    const snapPrefsEpoch = this.failedPrefs !== null ? this.prefsFailedEpoch : null;

    const prevDiscard = this.discardInProgress ?? Promise.resolve();
    const prevBoth = Promise.allSettled([
      prevDiscard,
      this.stageEnvChain,
      this.stagePrefsChain,
    ]);

    const discardOp = prevBoth.then(async () => {
      this.discardingEnvEpoch = snapEnvEpoch;
      this.discardingPrefsEpoch = snapPrefsEpoch;
      try {
        await this.ensureHydrated();
        const ws = await this.callbacks.getWindowSessionId();

        this.envStageGen += 1;
        const envGen = this.envStageGen;
        this.prefsStageGen += 1;
        const prefsGen = this.prefsStageGen;

        const envMatchesSnapshot =
          snapEnvEpoch !== null && this.envFailedEpoch === snapEnvEpoch;
        const prefsMatchesSnapshot =
          snapPrefsEpoch !== null && this.prefsFailedEpoch === snapPrefsEpoch;

        const remainingEnv = normalizeEnvPatch({
          ...(!envMatchesSnapshot ? (this.failedEnvPatch ?? {}) : {}),
          ...(this.inFlightEnvPatch ?? {}),
          ...(this.pendingEnvPatch ?? {}),
          ...this.debouncedEnvPatch,
          ...(this.debouncedPort !== null ? { port: this.debouncedPort } : {}),
        });
        const remainingPrefs =
          this.debouncedPrefs ??
          this.pendingPrefs ??
          this.inFlightPrefs ??
          (!prefsMatchesSnapshot ? this.failedPrefs : null);

        if (remainingEnv === null && remainingPrefs === null) {
          await desktopApi.discardStagedSettings(ws, envGen, prefsGen);
        } else {
          await desktopApi.stagePendingEnv(ws, envGen, remainingEnv);
          await desktopApi.stagePendingPrefs(ws, prefsGen, remainingPrefs);
        }

        // 仅在原生 IPC 明确成功后，且仅清理属于本次快照代际的失败草稿
        if (snapEnvEpoch !== null && this.envFailedEpoch === snapEnvEpoch) {
          this.failedEnvPatch = null;
          this.envError = null;
          if (!this.envSaving && this.pendingEnvPatch === null) {
            this.envSaveState = "idle";
          }
        }
        if (snapPrefsEpoch !== null && this.prefsFailedEpoch === snapPrefsEpoch) {
          this.failedPrefs = null;
          this.prefsError = null;
          if (!this.prefsSaving && this.pendingPrefs === null) {
            this.prefsSaveState = "idle";
          }
        }
        this.ackedEnvStageGen = Math.max(this.ackedEnvStageGen, envGen);
        this.ackedPrefsStageGen = Math.max(this.ackedPrefsStageGen, prefsGen);
        this.emit();
      } finally {
        if (this.discardInProgress === discardOp) {
          this.discardInProgress = null;
          this.discardingEnvEpoch = null;
          this.discardingPrefsEpoch = null;
        }
      }
    });

    this.discardInProgress = discardOp;
    this.discardingEnvEpoch = snapEnvEpoch;
    this.discardingPrefsEpoch = snapPrefsEpoch;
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

  private syncStagedEnv(): Promise<StageSyncOutcome> {
    this.envStageGen += 1;
    const myGen = this.envStageGen;
    let outcome: StageSyncOutcome = "error";
    this.stageEnvChain = this.stageEnvChain
      .catch(() => {})
      .then(async () => {
        if (myGen !== this.envStageGen) {
          outcome = "superseded";
          return;
        }
        await this.ensureHydrated();
        if (myGen !== this.envStageGen) {
          outcome = "superseded";
          return;
        }
        const ws = await this.callbacks.getWindowSessionId();
        if (myGen !== this.envStageGen) {
          outcome = "superseded";
          return;
        }
        const patch = this.buildUnsavedEnvPatch();
        await desktopApi.stagePendingEnv(ws, myGen, patch);
        this.ackedEnvStageGen = Math.max(this.ackedEnvStageGen, myGen);
        outcome = myGen === this.envStageGen ? "synced" : "superseded";
      })
      .catch(() => {
        outcome = "error";
      });
    return this.stageEnvChain.then(() => {
      if (outcome === "synced" && this.ackedEnvStageGen !== this.envStageGen) {
        return "superseded";
      }
      return outcome;
    });
  }

  private syncStagedPrefs(): Promise<StageSyncOutcome> {
    this.prefsStageGen += 1;
    const myGen = this.prefsStageGen;
    let outcome: StageSyncOutcome = "error";
    this.stagePrefsChain = this.stagePrefsChain
      .catch(() => {})
      .then(async () => {
        if (myGen !== this.prefsStageGen) {
          outcome = "superseded";
          return;
        }
        await this.ensureHydrated();
        if (myGen !== this.prefsStageGen) {
          outcome = "superseded";
          return;
        }
        const ws = await this.callbacks.getWindowSessionId();
        if (myGen !== this.prefsStageGen) {
          outcome = "superseded";
          return;
        }
        const unsaved = this.getUnsavedPrefs();
        await desktopApi.stagePendingPrefs(ws, myGen, unsaved);
        this.ackedPrefsStageGen = Math.max(this.ackedPrefsStageGen, myGen);
        outcome = myGen === this.prefsStageGen ? "synced" : "superseded";
      })
      .catch(() => {
        outcome = "error";
      });
    return this.stagePrefsChain.then(() => {
      if (outcome === "synced" && this.ackedPrefsStageGen !== this.prefsStageGen) {
        return "superseded";
      }
      return outcome;
    });
  }

  /** 显式同步并等待 Rust 侧确认已接管最新完整草稿；区分代际被超越与真实 IPC 错误，在有限轮次内自动追平最新代际 */
  async syncStagedNow(): Promise<boolean> {
    try {
      await this.ensureHydrated();
    } catch {
      return false;
    }

    for (let round = 0; round < 8; round += 1) {
      const [envOutcome, prefsOutcome] = await Promise.all([
        this.syncStagedEnv(),
        this.syncStagedPrefs(),
      ]);
      if (envOutcome === "error" || prefsOutcome === "error") {
        return false;
      }
      if (
        envOutcome === "synced" &&
        prefsOutcome === "synced" &&
        this.ackedEnvStageGen === this.envStageGen &&
        this.ackedPrefsStageGen === this.prefsStageGen
      ) {
        return true;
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

  /**
   * 将被用户回退的非法端口草稿从防抖、排队、失败补丁与 Rust 暂存区一并清除：
   * - 保留已排队的同目标回滚补偿（避免 blur 误删正在回滚的补偿写回）；
   * - 若有不同端口在途或已落盘为中间端口，立即调度补偿写回 safePort。
   */
  reconcileRevertedPort(safePort: number, currentPersistedPort?: number) {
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
    if (this.pendingEnvPatch?.port != null && this.pendingEnvPatch.port !== safePort) {
      this.pendingEnvPatch = omitPortKey(this.pendingEnvPatch);
      changed = true;
    }
    // 保留等于 safePort 的失败补偿草稿，直到确认恢复落盘或用户输入新合法端口
    if (this.failedEnvPatch?.port != null && this.failedEnvPatch.port !== safePort) {
      this.failedEnvPatch = omitPortKey(this.failedEnvPatch);
      this.envFailedEpoch += 1;
      if (this.failedEnvPatch === null && !this.envSaving) {
        this.envError = null;
        this.envSaveState = "idle";
      }
      changed = true;
    }

    const inFlightDifferent =
      this.inFlightEnvPatch?.port != null && this.inFlightEnvPatch.port !== safePort;
    const persistedDifferent =
      currentPersistedPort !== undefined &&
      currentPersistedPort !== safePort &&
      this.inFlightEnvPatch?.port !== safePort &&
      this.pendingEnvPatch?.port !== safePort;

    if ((inFlightDifferent || persistedDifferent) && !this.frozenForQuit) {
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
    this.envFailedEpoch += 1;
    return this.enqueueEnvPatch(retryPatch);
  }

  private enqueueEnvPatch(patch: EnvSettingsPatch): Promise<void> {
    const failedBeingDiscarded =
      this.discardInProgress !== null &&
      this.discardingEnvEpoch !== null &&
      this.discardingEnvEpoch === this.envFailedEpoch;

    const merged: EnvSettingsPatch = {
      ...(!failedBeingDiscarded ? (this.failedEnvPatch ?? {}) : {}),
      ...(this.pendingEnvPatch ?? {}),
      ...patch,
    };
    if (!failedBeingDiscarded && this.failedEnvPatch !== null) {
      this.failedEnvPatch = null;
      this.envFailedEpoch += 1;
    }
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
          if (this.discardInProgress) {
            await this.discardInProgress.catch(() => {});
          }
          const current = this.pendingEnvPatch;
          if (!current) {
            break;
          }
          this.pendingEnvPatch = null;
          this.inFlightEnvPatch = current;
          try {
            const ws = await this.callbacks.getWindowSessionId();
            const writeGen = ++this.envWriteGen;
            const saved = await desktopApi.saveEnvSettings(ws, writeGen, current);
            this.inFlightEnvPatch = null;
            this.callbacks.onEnvSaved(saved);
          } catch (err) {
            this.inFlightEnvPatch = null;
            // 保留失败补丁与请求期间新排队的修改，绝不丢弃未落盘改动
            this.failedEnvPatch = {
              ...(this.failedEnvPatch ?? {}),
              ...current,
              ...(this.pendingEnvPatch ?? {}),
            };
            this.envFailedEpoch += 1;
            this.pendingEnvPatch = null;
            this.envSaveState = "error";
            this.envError = String(err);
            void this.syncStagedEnv();
            this.emit();
            throw err;
          }
        }
        if (this.failedEnvPatch === null) {
          this.envSaveState = "saved";
          this.envError = null;
        } else {
          this.envSaveState = "error";
        }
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
    this.prefsFailedEpoch += 1;
    return this.enqueuePrefs(retry);
  }

  private enqueuePrefs(target: AppPreferences): Promise<void> {
    const failedBeingDiscarded =
      this.discardInProgress !== null &&
      this.discardingPrefsEpoch !== null &&
      this.discardingPrefsEpoch === this.prefsFailedEpoch;
    if (!failedBeingDiscarded && this.failedPrefs !== null) {
      this.failedPrefs = null;
      this.prefsFailedEpoch += 1;
    }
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
          if (this.discardInProgress) {
            await this.discardInProgress.catch(() => {});
          }
          const current = this.pendingPrefs;
          if (!current) {
            break;
          }
          this.pendingPrefs = null;
          this.inFlightPrefs = current;
          const reqGen = this.prefsWriteGen;
          try {
            const ws = await this.callbacks.getWindowSessionId();
            const writeGen = ++this.prefsSaveSeq;
            const saved = await desktopApi.saveAppPreferences(ws, writeGen, current);
            this.inFlightPrefs = null;
            const isLatest =
              this.prefsWriteGen === reqGen &&
              this.pendingPrefs === null &&
              this.debouncedPrefs === null;
            this.callbacks.onPrefsSaved(saved, isLatest);
          } catch (err) {
            this.inFlightPrefs = null;
            this.failedPrefs = this.pendingPrefs ?? current;
            this.prefsFailedEpoch += 1;
            this.pendingPrefs = null;
            this.prefsSaveState = "error";
            this.prefsError = String(err);
            void this.syncStagedPrefs();
            this.emit();
            throw err;
          }
        }
        if (this.failedPrefs === null) {
          this.prefsSaveState = "saved";
          this.prefsError = null;
        } else {
          this.prefsSaveState = "error";
        }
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
      if (this.discardInProgress) {
        await this.discardInProgress.catch(() => {});
      }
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
        this.discardInProgress !== null ||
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
