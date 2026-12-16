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

type EnvFieldKey =
  | "port"
  | "host"
  | "enable_ipv6"
  | "trust_lan"
  | "log_level"
  | "quota_alert_enabled"
  | "apns_enabled"
  | "live_activity_push_enabled";

type EnvFieldGenMap = Partial<Record<EnvFieldKey, number>>;

const ENV_FIELD_KEYS: readonly EnvFieldKey[] = [
  "port",
  "host",
  "enable_ipv6",
  "trust_lan",
  "log_level",
  "quota_alert_enabled",
  "apns_enabled",
  "live_activity_push_enabled",
];

export interface SettingsQueueSnapshot {
  envSaveState: SaveState;
  prefsSaveState: SaveState;
  envError: string | null;
  prefsError: string | null;
  hasFailedEnv: boolean;
  hasFailedPrefs: boolean;
  frozenForQuit: boolean;
  discarding: boolean;
  discardCompletedSeq: number;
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

function omitPortGen(gens: EnvFieldGenMap): EnvFieldGenMap {
  if (gens.port === undefined) return gens;
  const next: EnvFieldGenMap = { ...gens };
  delete next.port;
  return next;
}

function stampEnvGens(patch: EnvSettingsPatch, gen: number): EnvFieldGenMap {
  const gens: EnvFieldGenMap = {};
  for (const key of ENV_FIELD_KEYS) {
    if (patch[key] != null) {
      gens[key] = gen;
    }
  }
  return gens;
}

function maxEnvGen(gens: EnvFieldGenMap): number {
  let best = 0;
  for (const key of ENV_FIELD_KEYS) {
    const g = gens[key];
    if (g !== undefined && g > best) best = g;
  }
  return best;
}

function filterEnvAboveGen(
  patch: EnvSettingsPatch | null,
  gens: EnvFieldGenMap,
  cutoffGen: number,
): { patch: EnvSettingsPatch | null; gens: EnvFieldGenMap } {
  if (!patch) return { patch: null, gens: {} };
  const out: EnvSettingsPatch = {};
  const outGens: EnvFieldGenMap = {};
  for (const key of ENV_FIELD_KEYS) {
    const val = patch[key];
    if (val == null) continue;
    const g = gens[key] ?? 0;
    if (g > cutoffGen) {
      (out as Record<string, unknown>)[key] = val;
      outGens[key] = g;
    }
  }
  return { patch: normalizeEnvPatch(out), gens: outGens };
}

/** 按单调编辑代际逐字段合并多层 .env 补丁：较新代际始终优先，同代际时靠后图层覆盖靠前图层 */
function mergeEnvLayersByGen(
  ...layers: Array<{ patch: EnvSettingsPatch | null | undefined; gens: EnvFieldGenMap }>
): { patch: EnvSettingsPatch | null; gens: EnvFieldGenMap } {
  const out: EnvSettingsPatch = {};
  const outGens: EnvFieldGenMap = {};
  for (const layer of layers) {
    const p = layer.patch;
    if (!p) continue;
    for (const key of ENV_FIELD_KEYS) {
      const val = p[key];
      if (val == null) continue;
      const g = layer.gens[key] ?? 0;
      const prevG = outGens[key];
      if (prevG === undefined || g >= prevG) {
        (out as Record<string, unknown>)[key] = val;
        outGens[key] = g;
      }
    }
  }
  return { patch: normalizeEnvPatch(out), gens: outGens };
}

function pickLatestPrefs(
  ...candidates: Array<{ prefs: AppPreferences | null; gen: number }>
): { prefs: AppPreferences | null; gen: number } {
  let best: AppPreferences | null = null;
  let bestGen = -1;
  for (const item of candidates) {
    if (!item.prefs) continue;
    if (best === null || item.gen >= bestGen) {
      best = item.prefs;
      bestGen = item.gen;
    }
  }
  return { prefs: best, gen: best === null ? 0 : bestGen };
}

/**
 * 应用级设置持久化队列（生命周期高于设置页签）：
 * 1. 按字段级/对象级单调编辑代际合并防抖、排队、在途与失败草稿，并维护退休水位作废已被原生落盘或放弃取代的旧写入；
 * 2. 强制等待 Rust 原生草稿恢复完成后才允许向上游同步暂存，防止退出或早期同步误擦未恢复草稿；
 * 3. 严格按唯一非零退出请求 ID 隔离冻结/解冻与原生对账，并在解冻前完成部分成功项的磁盘回读；
 * 4. 暴露持久化版本号与跨页签放弃进度，确保设置页重挂载不会用旧读覆盖较新保存或复活已放弃草稿。
 */
export class SettingsSaveQueue {
  private envEditSeq = 0;
  private envRetiredUpToGen = 0;
  private envPersistRev = 0;
  private envTimer: number | null = null;
  private portTimer: number | null = null;
  private debouncedEnvPatch: EnvSettingsPatch = {};
  private debouncedEnvGens: EnvFieldGenMap = {};
  private debouncedPort: number | null = null;
  private debouncedPortGen = 0;
  private inFlightEnvPatch: EnvSettingsPatch | null = null;
  private inFlightEnvGens: EnvFieldGenMap = {};
  private pendingEnvPatch: EnvSettingsPatch | null = null;
  private pendingEnvGens: EnvFieldGenMap = {};
  private failedEnvPatch: EnvSettingsPatch | null = null;
  private failedEnvGens: EnvFieldGenMap = {};
  private envFailedEpoch = 0;
  private envSaving = false;
  private envLoopPromise: Promise<void> = Promise.resolve();
  private envWriteGen = 0;
  private envSaveState: SaveState = "idle";
  private envError: string | null = null;
  private envStageGen = 0;
  private ackedEnvStageGen = 0;
  private stageEnvChain: Promise<void> = Promise.resolve();

  private prefsPersistRev = 0;
  private prefsRetiredUpToGen = 0;
  private prefsTimer: number | null = null;
  private debouncedPrefs: AppPreferences | null = null;
  private debouncedPrefsGen = 0;
  private inFlightPrefs: AppPreferences | null = null;
  private inFlightPrefsGen = 0;
  private pendingPrefs: AppPreferences | null = null;
  private pendingPrefsGen = 0;
  private failedPrefs: AppPreferences | null = null;
  private failedPrefsGen = 0;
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
  private discardCompletedSeq = 0;

  private frozenForQuit = false;
  private activeQuitReqId: number | null = null;
  private handedOffQuitReqId: number | null = null;
  private handedOffEnvFieldGens: EnvFieldGenMap = {};
  private handedOffEnvMaxGen = 0;
  private handedOffPrefsMaxGen = 0;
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
      discarding: this.discardInProgress !== null,
      discardCompletedSeq: this.discardCompletedSeq,
    };
  }

  getEnvPersistRev(): number {
    return this.envPersistRev;
  }

  getPrefsPersistRev(): number {
    return this.prefsPersistRev;
  }

  getFailedEnvPatch(): EnvSettingsPatch | null {
    return this.failedEnvPatch ? { ...this.failedEnvPatch } : null;
  }

  isFrozenForQuit(): boolean {
    return this.frozenForQuit;
  }

  isDiscarding(): boolean {
    return this.discardInProgress !== null;
  }

  async waitForDiscardIdle(): Promise<void> {
    while (this.discardInProgress !== null) {
      const current = this.discardInProgress;
      await current.catch(() => {});
      if (this.discardInProgress === current) {
        break;
      }
    }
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
    return this.buildUnsavedEnvWithGens().patch;
  }

  getUnsavedPrefs(): AppPreferences | null {
    return this.pickUnsavedPrefsWithGen().prefs;
  }

  private buildUnsavedEnvWithGens(): {
    patch: EnvSettingsPatch | null;
    gens: EnvFieldGenMap;
  } {
    return mergeEnvLayersByGen(
      { patch: this.failedEnvPatch, gens: this.failedEnvGens },
      { patch: this.inFlightEnvPatch, gens: this.inFlightEnvGens },
      { patch: this.pendingEnvPatch, gens: this.pendingEnvGens },
      { patch: this.debouncedEnvPatch, gens: this.debouncedEnvGens },
      this.debouncedPort !== null
        ? { patch: { port: this.debouncedPort }, gens: { port: this.debouncedPortGen } }
        : { patch: null, gens: {} },
    );
  }

  private pickUnsavedPrefsWithGen(): { prefs: AppPreferences | null; gen: number } {
    return pickLatestPrefs(
      { prefs: this.failedPrefs, gen: this.failedPrefsGen },
      { prefs: this.inFlightPrefs, gen: this.inFlightPrefsGen },
      { prefs: this.pendingPrefs, gen: this.pendingPrefsGen },
      { prefs: this.debouncedPrefs, gen: this.debouncedPrefsGen },
    );
  }

  /** 原生退出准备阶段冻结前端新编辑并停掉防抖定时器，绑定当前退出请求 ID 并通知 UI 禁用编辑控件 */
  beginQuitPrepare(reqId: number) {
    this.frozenForQuit = true;
    this.activeQuitReqId = reqId;
    this.handedOffQuitReqId = null;
    this.handedOffEnvFieldGens = {};
    this.handedOffEnvMaxGen = 0;
    this.handedOffPrefsMaxGen = 0;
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

  /** 确认退出交接给 Rust 前记录已交接快照的精确编辑代际，供后续权威对账保留代际与退休旧排队写入 */
  markQuitHandedOff(reqId: number) {
    if (this.activeQuitReqId === reqId && !this.abortedQuitReqIds.has(reqId)) {
      this.handedOffQuitReqId = reqId;
      const envSnap = this.buildUnsavedEnvWithGens();
      this.handedOffEnvFieldGens = { ...envSnap.gens };
      this.handedOffEnvMaxGen = Math.max(this.envEditSeq, maxEnvGen(envSnap.gens));
      const prefsSnap = this.pickUnsavedPrefsWithGen();
      this.handedOffPrefsMaxGen = Math.max(this.prefsWriteGen, prefsSnap.gen);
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

  /** 将已停掉定时器的冻结防抖缓冲按原编辑代际迁移到失败草稿区，避免成为无定时器残留缓冲或被旧在途请求覆盖 */
  private promoteFrozenDebouncedToFailed(reason: string): boolean {
    let changed = false;
    const frozenEnvLayers: Array<{ patch: EnvSettingsPatch | null; gens: EnvFieldGenMap }> = [];
    if (this.envTimer === null && Object.keys(this.debouncedEnvPatch).length > 0) {
      frozenEnvLayers.push({
        patch: this.debouncedEnvPatch,
        gens: this.debouncedEnvGens,
      });
      this.debouncedEnvPatch = {};
      this.debouncedEnvGens = {};
      changed = true;
    }
    if (this.portTimer === null && this.debouncedPort !== null) {
      frozenEnvLayers.push({
        patch: { port: this.debouncedPort },
        gens: { port: this.debouncedPortGen },
      });
      this.debouncedPort = null;
      this.debouncedPortGen = 0;
      changed = true;
    }
    if (frozenEnvLayers.length > 0) {
      const merged = mergeEnvLayersByGen(
        { patch: this.failedEnvPatch, gens: this.failedEnvGens },
        ...frozenEnvLayers,
      );
      if (merged.patch) {
        this.failedEnvPatch = merged.patch;
        this.failedEnvGens = merged.gens;
        this.envFailedEpoch += 1;
        this.envError = this.envError ?? reason;
        this.envSaveState = "error";
        changed = true;
      }
    }

    if (this.prefsTimer === null && this.debouncedPrefs !== null) {
      const frozenPrefs = this.debouncedPrefs;
      const frozenGen = this.debouncedPrefsGen;
      this.debouncedPrefs = null;
      this.debouncedPrefsGen = 0;
      const chosen = pickLatestPrefs(
        { prefs: this.failedPrefs, gen: this.failedPrefsGen },
        { prefs: frozenPrefs, gen: frozenGen },
      );
      this.failedPrefs = chosen.prefs;
      this.failedPrefsGen = chosen.gen;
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
      const preHydratePrefsRev = this.prefsPersistRev;
      const req = desktopApi.getStagedSettings().then(
        (staged) => {
          const effectiveStaged =
            this.prefsPersistRev !== preHydratePrefsRev
              ? { ...staged, prefs: null, prefs_error: null }
              : staged;
          this.mergeStagedFromNative(effectiveStaged, false);
          this.hydrated = true;
          this.lastHydratedView = effectiveStaged;
          return effectiveStaged;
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
   * 收到原生退出受阻事件时严格按唯一非零 req_id 与阶段处置（绝不使用 null 通配符）：
   * - prepare_timeout：仅在 activeQuitReqId === reqId 时保留前端草稿并解冻；
   * - native_flush_failed：若 reqId 匹配已交接请求，退休全部被该原生快照覆盖的旧排队/在途写入、保留原编辑代际并先回读磁盘再解冻；
   * - 若是仅托盘退出失败后窗口才重开（activeQuitReqId === null），仅做非破坏性草稿合并且绝不解除后续编号退出的冻结。
   */
  async reconcileAfterQuitBlocked(
    payload: QuitBlockedPayload,
  ): Promise<StagedSettingsView> {
    const reqId = payload.req_id;
    const phase = payload.phase;

    if (phase === "prepare_timeout") {
      this.abortedQuitReqIds.add(reqId);
      if (this.activeQuitReqId !== reqId) {
        return this.lastHydratedView;
      }
      if (this.frozenForQuit) {
        this.promoteFrozenDebouncedToFailed(
          payload.reason || "前台设置草稿交接超时，已保留当前修改，请重试保存。",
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

    const isExactActiveReq = this.activeQuitReqId === reqId;
    const isTrayOnlyReopen = this.activeQuitReqId === null && !this.frozenForQuit;
    if (!isExactActiveReq && !isTrayOnlyReopen) {
      return this.lastHydratedView;
    }

    const canAuthoritativeReconcile =
      isExactActiveReq &&
      this.frozenForQuit &&
      this.handedOffQuitReqId === reqId;

    const preservedEnvGens = canAuthoritativeReconcile
      ? { ...this.handedOffEnvFieldGens }
      : {};
    const preservedEnvMaxGen = canAuthoritativeReconcile ? this.handedOffEnvMaxGen : 0;
    const preservedPrefsMaxGen = canAuthoritativeReconcile
      ? this.handedOffPrefsMaxGen
      : 0;

    try {
      const staged = await desktopApi.getStagedSettings();
      if (canAuthoritativeReconcile) {
        if (this.activeQuitReqId !== reqId) {
          return staged;
        }

        const hadFrozenEnv =
          Object.keys(this.debouncedEnvPatch).length > 0 ||
          this.debouncedPort !== null ||
          this.pendingEnvPatch !== null ||
          this.inFlightEnvPatch !== null ||
          this.failedEnvPatch !== null;
        const hadFrozenPrefs =
          this.debouncedPrefs !== null ||
          this.pendingPrefs !== null ||
          this.inFlightPrefs !== null ||
          this.failedPrefs !== null;

        // 推进退休水位：退休所有已被本次原生快照取代的旧排队与旧在途保存，防止它们后续落盘覆盖较新的原生结果或覆盖失败草稿
        this.envRetiredUpToGen = Math.max(this.envRetiredUpToGen, preservedEnvMaxGen);
        this.prefsRetiredUpToGen = Math.max(
          this.prefsRetiredUpToGen,
          preservedPrefsMaxGen,
        );
        this.clearDebounceTimersOnly();
        this.debouncedEnvPatch = {};
        this.debouncedEnvGens = {};
        this.debouncedPort = null;
        this.debouncedPortGen = 0;
        this.debouncedPrefs = null;
        this.debouncedPrefsGen = 0;

        const keptPendingEnv = filterEnvAboveGen(
          this.pendingEnvPatch,
          this.pendingEnvGens,
          this.envRetiredUpToGen,
        );
        this.pendingEnvPatch = keptPendingEnv.patch;
        this.pendingEnvGens = keptPendingEnv.gens;
        if (this.pendingPrefsGen <= this.prefsRetiredUpToGen) {
          this.pendingPrefs = null;
          this.pendingPrefsGen = 0;
        }

        this.mergeStagedFromNative(
          staged,
          true,
          preservedEnvGens,
          preservedEnvMaxGen,
          preservedPrefsMaxGen,
        );

        // 在保持冻结期间先完成已原生落盘部分的磁盘回读，并递增持久化版本号
        const reloadTasks: Promise<void>[] = [];
        if (hadFrozenEnv && normalizeEnvPatch(staged.env_patch) === null) {
          reloadTasks.push(
            desktopApi
              .getEnvSettings()
              .then((saved) => {
                if (this.activeQuitReqId !== reqId) return;
                this.envPersistRev += 1;
                this.callbacks.onEnvSaved(saved);
              })
              .catch(() => {}),
          );
        }
        if (hadFrozenPrefs && staged.prefs === null) {
          const preReadPrefsGen = this.prefsWriteGen;
          reloadTasks.push(
            desktopApi
              .getAppPreferences()
              .then((saved) => {
                if (this.activeQuitReqId !== reqId) return;
                this.prefsPersistRev += 1;
                const isLatest =
                  this.prefsWriteGen === preReadPrefsGen &&
                  this.getUnsavedPrefs() === null;
                this.callbacks.onPrefsSaved(saved, isLatest);
              })
              .catch(() => {}),
          );
        }
        if (reloadTasks.length > 0) {
          await Promise.allSettled(reloadTasks);
        }
      } else {
        // 仅托盘退出失败后窗口重开场景：若等待期间已发起新一轮编号退出，绝不干预新退出
        if (this.activeQuitReqId !== null) {
          return staged;
        }
        this.mergeStagedFromNative(staged, false);
      }

      if (canAuthoritativeReconcile ? this.activeQuitReqId === reqId : this.activeQuitReqId === null) {
        this.hydrated = true;
        this.lastHydratedView = staged;
        this.hydratePromise = Promise.resolve(staged);
      }
      return staged;
    } catch {
      if (canAuthoritativeReconcile && this.activeQuitReqId === reqId) {
        this.promoteFrozenDebouncedToFailed(
          "退出时部分设置未保存，且读取原生暂存状态失败，请重试保存或放弃更改。",
        );
      }
      return EMPTY_STAGED;
    } finally {
      if (this.activeQuitReqId === reqId) {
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
      if (this.envTimer === null) {
        this.debouncedEnvPatch = {};
        this.debouncedEnvGens = {};
      }
      if (this.portTimer === null) {
        this.debouncedPort = null;
        this.debouncedPortGen = 0;
      }
      if (this.prefsTimer === null) {
        this.debouncedPrefs = null;
        this.debouncedPrefsGen = 0;
      }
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
    preservedEnvGens: EnvFieldGenMap = {},
    preservedEnvMaxGen = 0,
    preservedPrefsMaxGen = 0,
  ) {
    let changed = false;
    const cleanPatch = normalizeEnvPatch(staged.env_patch);
    if (cleanPatch) {
      if (authoritativeReconcile) {
        const nextGens: EnvFieldGenMap = {};
        for (const key of ENV_FIELD_KEYS) {
          if (cleanPatch[key] != null) {
            nextGens[key] = preservedEnvGens[key] ?? preservedEnvMaxGen;
          }
        }
        this.failedEnvPatch = { ...cleanPatch };
        this.failedEnvGens = nextGens;
      } else {
        const merged = mergeEnvLayersByGen(
          { patch: cleanPatch, gens: {} },
          { patch: this.failedEnvPatch, gens: this.failedEnvGens },
        );
        this.failedEnvPatch = merged.patch;
        this.failedEnvGens = merged.gens;
      }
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
      if (this.pendingEnvPatch === null) {
        if (this.failedEnvPatch !== null || this.envError !== null) {
          this.failedEnvPatch = null;
          this.failedEnvGens = {};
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
      const anyLocalUnsavedPrefs = this.getUnsavedPrefs();
      if (authoritativeReconcile || anyLocalUnsavedPrefs === null) {
        this.failedPrefs = staged.prefs;
        this.failedPrefsGen = authoritativeReconcile ? preservedPrefsMaxGen : 0;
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
      if (this.pendingPrefs === null) {
        if (this.failedPrefs !== null || this.prefsError !== null) {
          this.failedPrefs = null;
          this.failedPrefsGen = 0;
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
   * 1. 与双路保存循环及暂存链严格串行化，并通过快照向全应用广播 discarding 状态；
   * 2. 成功放弃后推进退休水位，确保此前在途的旧失败请求绝不会在放弃后把已放弃草稿复活回来。
   */
  async discardFailedDrafts(): Promise<void> {
    const snapEnvEpoch = this.failedEnvPatch !== null ? this.envFailedEpoch : null;
    const snapPrefsEpoch = this.failedPrefs !== null ? this.prefsFailedEpoch : null;
    const snapEnvMaxGen =
      this.failedEnvPatch !== null
        ? Math.max(maxEnvGen(this.failedEnvGens), this.envEditSeq)
        : 0;
    const snapPrefsMaxGen =
      this.failedPrefs !== null
        ? Math.max(this.failedPrefsGen, this.prefsWriteGen)
        : 0;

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

        // 放弃快照时同时排除被该快照覆盖的旧在途写入（代际 <= snapMaxGen）
        const activeInFlightEnv = filterEnvAboveGen(
          this.inFlightEnvPatch,
          this.inFlightEnvGens,
          envMatchesSnapshot ? snapEnvMaxGen : this.envRetiredUpToGen,
        );
        const remainingEnv = mergeEnvLayersByGen(
          !envMatchesSnapshot
            ? { patch: this.failedEnvPatch, gens: this.failedEnvGens }
            : { patch: null, gens: {} },
          activeInFlightEnv,
          { patch: this.pendingEnvPatch, gens: this.pendingEnvGens },
          { patch: this.debouncedEnvPatch, gens: this.debouncedEnvGens },
          this.debouncedPort !== null
            ? { patch: { port: this.debouncedPort }, gens: { port: this.debouncedPortGen } }
            : { patch: null, gens: {} },
        ).patch;
        const activeInFlightPrefs =
          !prefsMatchesSnapshot || this.inFlightPrefsGen > snapPrefsMaxGen
            ? { prefs: this.inFlightPrefs, gen: this.inFlightPrefsGen }
            : { prefs: null, gen: 0 };
        const remainingPrefs = pickLatestPrefs(
          !prefsMatchesSnapshot
            ? { prefs: this.failedPrefs, gen: this.failedPrefsGen }
            : { prefs: null, gen: 0 },
          activeInFlightPrefs,
          { prefs: this.pendingPrefs, gen: this.pendingPrefsGen },
          { prefs: this.debouncedPrefs, gen: this.debouncedPrefsGen },
        ).prefs;

        if (remainingEnv === null && remainingPrefs === null) {
          await desktopApi.discardStagedSettings(ws, envGen, prefsGen);
        } else {
          await desktopApi.stagePendingEnv(ws, envGen, remainingEnv);
          await desktopApi.stagePendingPrefs(ws, prefsGen, remainingPrefs);
        }

        // 仅在原生 IPC 明确成功后推进退休水位并清理属于本次快照代际的失败草稿
        if (snapEnvEpoch !== null && this.envFailedEpoch === snapEnvEpoch) {
          this.envRetiredUpToGen = Math.max(this.envRetiredUpToGen, snapEnvMaxGen);
          this.failedEnvPatch = null;
          this.failedEnvGens = {};
          this.envError = null;
          if (!this.envSaving && this.pendingEnvPatch === null) {
            this.envSaveState = "idle";
          }
        }
        if (snapPrefsEpoch !== null && this.prefsFailedEpoch === snapPrefsEpoch) {
          this.prefsRetiredUpToGen = Math.max(
            this.prefsRetiredUpToGen,
            snapPrefsMaxGen,
          );
          this.failedPrefs = null;
          this.failedPrefsGen = 0;
          this.prefsError = null;
          if (!this.prefsSaving && this.pendingPrefs === null) {
            this.prefsSaveState = "idle";
          }
        }
        this.ackedEnvStageGen = Math.max(this.ackedEnvStageGen, envGen);
        this.ackedPrefsStageGen = Math.max(this.ackedPrefsStageGen, prefsGen);
        this.discardCompletedSeq += 1;
      } finally {
        if (this.discardInProgress === discardOp) {
          this.discardInProgress = null;
          this.discardingEnvEpoch = null;
          this.discardingPrefsEpoch = null;
        }
        this.emit();
      }
    });

    this.discardInProgress = discardOp;
    this.discardingEnvEpoch = snapEnvEpoch;
    this.discardingPrefsEpoch = snapPrefsEpoch;
    this.emit();
    const swallowedForChain = discardOp.catch(() => {});
    this.stageEnvChain = swallowedForChain;
    this.stagePrefsChain = swallowedForChain;
    await discardOp;
  }

  private emit() {
    for (const fn of this.listeners) fn();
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
        const patch = this.buildUnsavedEnvWithGens().patch;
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
    if (this.frozenForQuit || this.discardInProgress !== null) return;
    const clean = normalizeEnvPatch(patch);
    if (!clean) return;
    const gen = ++this.envEditSeq;
    const gens = stampEnvGens(clean, gen);
    if (debounceMs > 0) {
      const merged = mergeEnvLayersByGen(
        { patch: this.debouncedEnvPatch, gens: this.debouncedEnvGens },
        { patch: clean, gens },
      );
      this.debouncedEnvPatch = merged.patch ?? {};
      this.debouncedEnvGens = merged.gens;
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
      }
      void this.syncStagedEnv();
      this.envTimer = window.setTimeout(() => {
        this.envTimer = null;
        if (this.frozenForQuit) return;
        const queued = this.debouncedEnvPatch;
        const queuedGens = this.debouncedEnvGens;
        this.debouncedEnvPatch = {};
        this.debouncedEnvGens = {};
        if (Object.keys(queued).length > 0) {
          void this.enqueueEnvPatch(queued, queuedGens).catch(() => {});
        }
      }, debounceMs);
    } else {
      const merged = mergeEnvLayersByGen(
        { patch: this.debouncedEnvPatch, gens: this.debouncedEnvGens },
        { patch: clean, gens },
      );
      this.debouncedEnvPatch = {};
      this.debouncedEnvGens = {};
      if (this.envTimer !== null) {
        window.clearTimeout(this.envTimer);
        this.envTimer = null;
      }
      if (merged.patch) {
        void this.enqueueEnvPatch(merged.patch, merged.gens).catch(() => {});
      }
    }
  }

  schedulePort(port: number, debounceMs = 450) {
    if (this.frozenForQuit || this.discardInProgress !== null) return;
    const gen = ++this.envEditSeq;
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPort = port;
      this.debouncedPortGen = gen;
      void this.syncStagedEnv();
      this.portTimer = window.setTimeout(() => {
        this.portTimer = null;
        if (this.frozenForQuit) return;
        const p = this.debouncedPort;
        const pGen = this.debouncedPortGen;
        this.debouncedPort = null;
        this.debouncedPortGen = 0;
        if (p !== null) {
          void this.enqueueEnvPatch({ port: p }, { port: pGen }).catch(() => {});
        }
      }, debounceMs);
    } else {
      this.debouncedPort = null;
      this.debouncedPortGen = 0;
      void this.enqueueEnvPatch({ port }, { port: gen }).catch(() => {});
    }
  }

  /**
   * 将被用户回退的非法端口草稿从防抖、排队、失败补丁与 Rust 暂存区一并清除：
   * - 保留等于 safePort 的排队或失败补偿（避免 blur 误删正在回滚或待重试的补偿写回）；
   * - 若有不同端口在途或已落盘为中间端口，立即以最新编辑代际调度补偿写回 safePort。
   */
  reconcileRevertedPort(safePort: number, currentPersistedPort?: number) {
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    let changed = false;
    if (this.debouncedPort !== null) {
      this.debouncedPort = null;
      this.debouncedPortGen = 0;
      changed = true;
    }
    if (this.debouncedEnvPatch.port != null) {
      const nextDebounced = omitPortKey(this.debouncedEnvPatch);
      this.debouncedEnvPatch = nextDebounced ?? {};
      this.debouncedEnvGens = omitPortGen(this.debouncedEnvGens);
      changed = true;
    }
    if (this.pendingEnvPatch?.port != null && this.pendingEnvPatch.port !== safePort) {
      this.pendingEnvPatch = omitPortKey(this.pendingEnvPatch);
      this.pendingEnvGens = omitPortGen(this.pendingEnvGens);
      changed = true;
    }
    if (this.failedEnvPatch?.port != null && this.failedEnvPatch.port !== safePort) {
      this.failedEnvPatch = omitPortKey(this.failedEnvPatch);
      this.failedEnvGens = omitPortGen(this.failedEnvGens);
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
      const gen = ++this.envEditSeq;
      void this.enqueueEnvPatch({ port: safePort }, { port: gen }).catch(() => {});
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
      this.debouncedPortGen = 0;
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
    if (this.frozenForQuit || this.discardInProgress !== null || !this.failedEnvPatch) {
      return this.envLoopPromise;
    }
    const retryPatch = this.failedEnvPatch;
    const retryGen = ++this.envEditSeq;
    const retryGens = stampEnvGens(retryPatch, retryGen);
    this.failedEnvPatch = null;
    this.failedEnvGens = {};
    this.envFailedEpoch += 1;
    return this.enqueueEnvPatch(retryPatch, retryGens);
  }

  private enqueueEnvPatch(
    patch: EnvSettingsPatch,
    patchGens: EnvFieldGenMap,
  ): Promise<void> {
    const failedBeingDiscarded =
      this.discardInProgress !== null &&
      this.discardingEnvEpoch !== null &&
      this.discardingEnvEpoch === this.envFailedEpoch;

    const merged = mergeEnvLayersByGen(
      !failedBeingDiscarded
        ? { patch: this.failedEnvPatch, gens: this.failedEnvGens }
        : { patch: null, gens: {} },
      { patch: this.pendingEnvPatch, gens: this.pendingEnvGens },
      { patch, gens: patchGens },
    );
    if (!failedBeingDiscarded && this.failedEnvPatch !== null) {
      this.failedEnvPatch = null;
      this.failedEnvGens = {};
      this.envFailedEpoch += 1;
    }
    this.pendingEnvPatch = merged.patch;
    this.pendingEnvGens = merged.gens;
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
          const filtered = filterEnvAboveGen(
            this.pendingEnvPatch,
            this.pendingEnvGens,
            this.envRetiredUpToGen,
          );
          this.pendingEnvPatch = null;
          this.pendingEnvGens = {};
          const current = filtered.patch;
          const currentGens = filtered.gens;
          if (!current) {
            break;
          }
          this.inFlightEnvPatch = current;
          this.inFlightEnvGens = currentGens;
          try {
            const ws = await this.callbacks.getWindowSessionId();
            const writeGen = ++this.envWriteGen;
            const saved = await desktopApi.saveEnvSettings(ws, writeGen, current);
            this.inFlightEnvPatch = null;
            this.inFlightEnvGens = {};
            // 若该写入已被原生落盘或放弃操作退休，忽略迟到回执避免污染状态
            const unretired = filterEnvAboveGen(
              current,
              currentGens,
              this.envRetiredUpToGen,
            );
            if (unretired.patch) {
              this.envPersistRev += 1;
              this.callbacks.onEnvSaved(saved);
            }
          } catch (err) {
            this.inFlightEnvPatch = null;
            this.inFlightEnvGens = {};
            if (this.discardInProgress) {
              await this.discardInProgress.catch(() => {});
            }
            // 仅保留尚未被原生对账或放弃操作退休的失败字段，并按编辑代际合并，绝不覆盖较新草稿或复活已放弃草稿
            const unretiredCurrent = filterEnvAboveGen(
              current,
              currentGens,
              this.envRetiredUpToGen,
            );
            const unretiredPending = filterEnvAboveGen(
              this.pendingEnvPatch,
              this.pendingEnvGens,
              this.envRetiredUpToGen,
            );
            this.pendingEnvPatch = null;
            this.pendingEnvGens = {};
            if (!unretiredCurrent.patch && !unretiredPending.patch) {
              continue;
            }
            const merged = mergeEnvLayersByGen(
              unretiredCurrent,
              { patch: this.failedEnvPatch, gens: this.failedEnvGens },
              unretiredPending,
            );
            this.failedEnvPatch = merged.patch;
            this.failedEnvGens = merged.gens;
            this.envFailedEpoch += 1;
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
    if (this.frozenForQuit || this.discardInProgress !== null) return;
    const gen = ++this.prefsWriteGen;
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (debounceMs > 0) {
      this.debouncedPrefs = next;
      this.debouncedPrefsGen = gen;
      void this.syncStagedPrefs();
      this.prefsTimer = window.setTimeout(() => {
        this.prefsTimer = null;
        if (this.frozenForQuit) return;
        const queued = this.debouncedPrefs;
        const queuedGen = this.debouncedPrefsGen;
        this.debouncedPrefs = null;
        this.debouncedPrefsGen = 0;
        if (queued) {
          void this.enqueuePrefs(queued, queuedGen).catch(() => {});
        }
      }, debounceMs);
    } else {
      this.debouncedPrefs = null;
      this.debouncedPrefsGen = 0;
      void this.enqueuePrefs(next, gen).catch(() => {});
    }
  }

  retryPrefsSave(): Promise<void> {
    if (this.frozenForQuit || this.discardInProgress !== null || !this.failedPrefs) {
      return this.prefsLoopPromise;
    }
    const retry = this.failedPrefs;
    const retryGen = ++this.prefsWriteGen;
    this.failedPrefs = null;
    this.failedPrefsGen = 0;
    this.prefsFailedEpoch += 1;
    return this.enqueuePrefs(retry, retryGen);
  }

  private enqueuePrefs(target: AppPreferences, targetGen: number): Promise<void> {
    const failedBeingDiscarded =
      this.discardInProgress !== null &&
      this.discardingPrefsEpoch !== null &&
      this.discardingPrefsEpoch === this.prefsFailedEpoch;
    const chosen = pickLatestPrefs(
      !failedBeingDiscarded
        ? { prefs: this.failedPrefs, gen: this.failedPrefsGen }
        : { prefs: null, gen: 0 },
      { prefs: this.pendingPrefs, gen: this.pendingPrefsGen },
      { prefs: target, gen: targetGen },
    );
    if (!failedBeingDiscarded && this.failedPrefs !== null) {
      this.failedPrefs = null;
      this.failedPrefsGen = 0;
      this.prefsFailedEpoch += 1;
    }
    this.pendingPrefs = chosen.prefs;
    this.pendingPrefsGen = chosen.gen;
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
          const currentGen = this.pendingPrefsGen;
          this.pendingPrefs = null;
          this.pendingPrefsGen = 0;
          if (!current || currentGen <= this.prefsRetiredUpToGen) {
            continue;
          }
          this.inFlightPrefs = current;
          this.inFlightPrefsGen = currentGen;
          try {
            const ws = await this.callbacks.getWindowSessionId();
            const writeGen = ++this.prefsSaveSeq;
            const saved = await desktopApi.saveAppPreferences(ws, writeGen, current);
            this.inFlightPrefs = null;
            this.inFlightPrefsGen = 0;
            if (currentGen <= this.prefsRetiredUpToGen) {
              continue;
            }
            this.prefsPersistRev += 1;
            const isLatest =
              this.prefsWriteGen === currentGen &&
              this.getUnsavedPrefs() === null;
            this.callbacks.onPrefsSaved(saved, isLatest);
          } catch (err) {
            this.inFlightPrefs = null;
            this.inFlightPrefsGen = 0;
            if (this.discardInProgress) {
              await this.discardInProgress.catch(() => {});
            }
            const keepCurrent = currentGen > this.prefsRetiredUpToGen;
            const keepPending =
              this.pendingPrefs !== null &&
              this.pendingPrefsGen > this.prefsRetiredUpToGen;
            // 若旧请求失败前用户已提交更新代际的完整偏好快照，直接跳过旧错误继续尝试提交最新快照
            if (keepPending && this.pendingPrefsGen > currentGen) {
              continue;
            }
            const pendingSnap = keepPending
              ? { prefs: this.pendingPrefs, gen: this.pendingPrefsGen }
              : { prefs: null, gen: 0 };
            this.pendingPrefs = null;
            this.pendingPrefsGen = 0;
            if (!keepCurrent && !keepPending) {
              continue;
            }
            const chosen = pickLatestPrefs(
              keepCurrent ? { prefs: current, gen: currentGen } : { prefs: null, gen: 0 },
              { prefs: this.failedPrefs, gen: this.failedPrefsGen },
              pendingSnap,
            );
            this.failedPrefs = chosen.prefs;
            this.failedPrefsGen = chosen.gen;
            this.prefsFailedEpoch += 1;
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
    if (this.frozenForQuit || this.discardInProgress !== null) return;
    const layers: Array<{ patch: EnvSettingsPatch | null; gens: EnvFieldGenMap }> = [];
    if (this.envTimer !== null) {
      window.clearTimeout(this.envTimer);
      this.envTimer = null;
    }
    if (Object.keys(this.debouncedEnvPatch).length > 0) {
      layers.push({ patch: this.debouncedEnvPatch, gens: this.debouncedEnvGens });
      this.debouncedEnvPatch = {};
      this.debouncedEnvGens = {};
    }
    if (this.portTimer !== null) {
      window.clearTimeout(this.portTimer);
      this.portTimer = null;
    }
    if (this.debouncedPort !== null) {
      layers.push({
        patch: { port: this.debouncedPort },
        gens: { port: this.debouncedPortGen },
      });
      this.debouncedPort = null;
      this.debouncedPortGen = 0;
    }
    if (layers.length > 0) {
      const merged = mergeEnvLayersByGen(...layers);
      if (merged.patch) {
        void this.enqueueEnvPatch(merged.patch, merged.gens).catch(() => {});
      }
    }

    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (this.debouncedPrefs) {
      const p = this.debouncedPrefs;
      const g = this.debouncedPrefsGen;
      this.debouncedPrefs = null;
      this.debouncedPrefsGen = 0;
      void this.enqueuePrefs(p, g).catch(() => {});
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

  /** 桌面端自更新前要求全部草稿真实落盘成功（区别于普通关窗允许后端暂存失败草稿），避免带错误配置下载整个更新包 */
  async drainAllForUpgrade(): Promise<boolean> {
    const handedOff = await this.drainAll();
    if (!handedOff) return false;
    return (
      this.failedEnvPatch === null &&
      this.failedPrefs === null &&
      this.pendingEnvPatch === null &&
      this.pendingPrefs === null &&
      !this.envSaving &&
      !this.prefsSaving &&
      !this.hasDebouncedEnv() &&
      !this.hasDebouncedPort() &&
      !this.hasDebouncedPrefs()
    );
  }

  /** 官方 mgy 安装前排空在途偏好写入，并确保未落盘的非路径偏好变更已同步给后端以便合并保留 */
  async drainPrefsForAdopt(): Promise<boolean> {
    if (this.discardInProgress) {
      await this.discardInProgress.catch(() => {});
    }
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    if (this.debouncedPrefs) {
      const p = this.debouncedPrefs;
      const g = this.debouncedPrefsGen;
      this.debouncedPrefs = null;
      this.debouncedPrefsGen = 0;
      void this.enqueuePrefs(p, g).catch(() => {});
    }
    if (this.prefsSaving || this.pendingPrefs) {
      await this.prefsLoopPromise.catch(() => {});
    }
    try {
      await this.ensureHydrated();
    } catch {
      return false;
    }
    for (let round = 0; round < 6; round += 1) {
      const outcome = await this.syncStagedPrefs();
      if (outcome === "error") return false;
      if (outcome === "synced" && this.ackedPrefsStageGen === this.prefsStageGen) {
        return true;
      }
    }
    return this.ackedPrefsStageGen === this.prefsStageGen;
  }

  /** 桌面端自更新回滚后从后端重新对账已落盘与剩余暂存草稿；若当前处于编号退出冻结则不越权劫持他方 req_id（由对应 mgy-quit-blocked 事件精准解冻） */
  async reconcileAfterExternalFlush(): Promise<void> {
    if (this.frozenForQuit) {
      return;
    }
    await this.reconcileAfterQuitBlocked({
      req_id: 0,
      phase: "native_flush_failed",
      reason: "",
    });
  }

  /** 后端完成官方 mgy 路径接管后，清理残留旧偏好草稿与失败态，并将 `prefsSaveSeq` 与后端代际精确对齐 */
  reconcileExternalPrefs(
    saved: AppPreferences,
    adoptedWriteGen: number,
    adoptedStageGen: number,
  ) {
    if (this.prefsTimer !== null) {
      window.clearTimeout(this.prefsTimer);
      this.prefsTimer = null;
    }
    this.debouncedPrefs = null;
    this.debouncedPrefsGen = 0;
    this.pendingPrefs = null;
    this.pendingPrefsGen = 0;
    this.failedPrefs = null;
    this.failedPrefsGen = 0;
    this.prefsError = null;
    this.prefsSaveState = "idle";
    // 对齐实际发往 IPC 的 prefsSaveSeq 与 prefsStageGen，确保接管后的第一次偏好保存不会被误判为过期请求
    this.prefsSaveSeq = Math.max(this.prefsSaveSeq, adoptedWriteGen);
    this.prefsWriteGen = Math.max(this.prefsWriteGen, adoptedWriteGen);
    this.prefsStageGen = Math.max(this.prefsStageGen, adoptedStageGen);
    this.prefsRetiredUpToGen = Math.max(this.prefsRetiredUpToGen, this.prefsWriteGen);
    this.prefsPersistRev += 1;
    this.prefsFailedEpoch += 1;
    this.ackedPrefsStageGen = this.prefsStageGen;
    this.lastHydratedView = {
      ...this.lastHydratedView,
      prefs: null,
      prefs_error: null,
    };
    this.emit();
    this.callbacks.onPrefsSaved(saved, true);
  }
}
