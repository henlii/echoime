// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors

export type WindowMode = "settings" | "wizard" | "transfer";
export type TabId = "appearance" | "input" | "models" | "voice" | "ai" | "sync" | "about";

export interface CustomPhraseItem {
  id: string;
  code: string;
  text: string;
  weight: number;
}

export type ModelKind = "llm" | "asr";

export interface ConfiguredModelItem {
  id: string;
  name: string;
  kind: ModelKind;
  providerId: string;
  providerName: string;
  baseUrl: string;
  backupUrl: string;
  hasApiKey: boolean;
  apiKeyMask: string;
  model: string;
  language: string;
  timeoutSec: number;
}

export interface ProviderTemplate {
  id: string;
  name: string;
  baseUrl: string;
  llmModels: string[];
  asrModels: string[];
  supportsAsr: boolean;
  note: string;
}

export interface ModelProvider {
  id: string;
  name: string;
  baseUrl: string;
  backupUrl: string;
  hasApiKey: boolean;
  apiKeyMask: string;
  llmModels: string[];
  asrModels: string[];
  supportsLlm: boolean;
  supportsAsr: boolean;
  language: string;
  timeoutSec: number;
  builtIn: boolean;
  note: string;
}

export interface ModelCard {
  id: string;
  name: string;
  badge: string;
  description: string;
  sizeLabel: string;
  installed: boolean;
  active: boolean;
}

export interface NodeOption {
  nodeId: string;
  label: string;
  online?: boolean;
  lastSeenMs?: number;
  platform?: string;
}

export interface IncomingItem {
  bucketLabel: string;
  name: string;
  sizeText: string;
  remotePath: string;
}

export interface AvailableUpdate {
  version: string;
  url: string;
  sha256: string;
  size: number;
  notes: string;
  publishedAt: string;
}

export interface DownloadProgress {
  label: string;
  stage: string;
  downloadedBytes: number;
  totalBytes: number;
  ratio: number;
}

export interface DictPackItem {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  installed: boolean;
  downloading: boolean;
  defaultEnabled: boolean;
  wordCount: number;
  size: number;
  version: string;
  updatedAt: string;
}

export interface DesktopConfig {
  serverPrimaryUrl: string;
  serverBackupUrl: string;
  serverUsername: string;
  serverPassword: string;
  useSeparateEndpoints: boolean;
  scEnabled: boolean;
  scPrimaryUrl: string;
  scBackupUrl: string;
  scUsername: string;
  scPassword: string;
  rimeEnabled: boolean;
  rimePrimaryUrl: string;
  rimeBackupUrl: string;
  rimeUsername: string;
  rimePassword: string;
  deviceId: string;
  displayName: string;
  rimeSyncIntervalMin: number;
  downloadsDir: string;
  voiceHotkey: string;
  aiHotkey: string;
  clipboardHotkey: string;
  asrMode: string;
  asrPrimaryUrl: string;
  asrBackupUrl: string;
  asrApiKey: string;
  asrModel: string;
  asrLanguage: string;
  offlineAsrModelId: string;
  offlineAsrCliPath: string;
  llmPostProcessEnabled: boolean;
  llmPrimaryUrl: string;
  llmBackupUrl: string;
  llmApiKey: string;
  llmModel: string;
  styleProfileWork: string;
  styleProfileCasual: string;
  modelMirrorPrefix: string;
  imeThemeId: string;
  imeHorizontal: boolean;
  imeFontSize: number;
  imeShowFloatingBar: boolean;
  imeShowModePill: boolean;
  onboardingCompleted: boolean;
  imeEmojiEnabled: boolean;
  imeAutoSpaceCnEn: boolean;
  imeAutoConvertSymbol: boolean;
  imeAutoPairPunct: boolean;
  imeRememberAppMode: boolean;
  offlinePrivacyMode: boolean;
  autoUpdate: boolean;
  updateManifestUrl: string;
  skippedUpdateVersion: string;
  lastUpdateCheckMs?: number;
  dictAutoUpdate?: boolean;
  dictManifestUrl?: string;
  lastDictCheckMs?: number;
  explorerContextMenuEnabled?: boolean;
  // Rime 外观与打字快捷键
  fontFace: string;
  cornerRadius: number;
  roundCorner: number;
  borderWidth: number;
  pageSize: number;
  switchKey: string;
  shiftMode: string;
  pageCommaPeriod: boolean;
  tradToggleHotkey: string;
  punctToggleHotkey: string;
  inputSchema: string;
  enableCorrection: boolean;
  fuzzyZhChSh: boolean;
  fuzzyLN: boolean;
  fuzzyFH: boolean;
  fuzzyRL: boolean;
  fuzzyAnAng: boolean;
  fuzzyEnEng: boolean;
  fuzzyInIng: boolean;
  fuzzyIanIang: boolean;
  fuzzyUanUang: boolean;
}

export interface TransferChatMessage {
  id: string;
  peerNodeId: string;
  senderNodeId: string;
  senderName: string;
  direction: "out" | "in" | "system";
  kind: "text" | "image" | "file" | "system";
  text: string;
  fileName: string;
  fileSize: number;
  fileSizeText: string;
  mimeType: string;
  localPath: string;
  remotePath: string;
  transport: "direct" | "webdav";
  status: "sending" | "sent" | "received" | "failed";
  timestampMs: number;
  previewDataUrl: string;
}

export interface PeerConnectionState {
  connected: boolean;
  transport: string;
  activeEndpoint: string;
  lastConnectedMs: number;
}

export interface AiActionItem {
  id: string;
  label: string;
}

export interface AppSnapshot {
  appVersion: string;
  windowMode: WindowMode;
  darkMode: boolean;
  builtinImeReady: boolean;
  tsfRegistered: boolean;
  isDefaultIme: boolean;
  selfInfo: string;
  paused: boolean;
  scHealthy: boolean;
  webdavHealthy: boolean;
  sseConnected: boolean;
  scStatus: string;
  rimeStatus: string;
  scCacheText: string;
  hasPendingLarge: boolean;
  pendingLargeText: string;
  rimeEnvSummary: string;
  voiceRecording: boolean;
  voiceStatus: string;
  modelEnvSummary: string;
  grammarModels: ModelCard[];
  offlineAsrModels: ModelCard[];
  modelDownload: DownloadProgress | null;
  aiInputText: string;
  aiOutputText: string;
  aiStatus: string;
  aiBusy: boolean;
  aiActions?: AiActionItem[];
  nodes: NodeOption[];
  queuedFiles: string[];
  incomingFiles: IncomingItem[];
  logsText: string;
  availableUpdate: AvailableUpdate | null;
  updateStatus: string;
  updateDownload: DownloadProgress | null;
  dictPacks?: DictPackItem[];
  dictSyncing?: boolean;
  dictStatus?: string;
  providers: ModelProvider[];
  customPhrases: CustomPhraseItem[];
  configuredModels: ConfiguredModelItem[];
  providerTemplates: ProviderTemplate[];
  selectedLlmModelId: string;
  selectedAsrModelId: string;
  selectedVoicePolishModelId: string;
  activeLlmProviderId: string;
  activeAsrProviderId: string;
  activeLlmSummary: string;
  activeAsrSummary: string;
  transferSessions?: Record<string, TransferChatMessage[]>;
  transferUnread?: Record<string, number>;
  transferTotalUnread?: number;
  peerStates?: Record<string, PeerConnectionState>;
  directReady?: boolean;
  config: DesktopConfig;
}

export interface HostEvent {
  type: "snapshot" | "toast" | "navigate" | "ai_chunk" | "provider_models";
  payload: unknown;
}

declare global {
  interface Window {
    chrome?: {
      webview?: {
        postMessage: (msg: string) => void;
        addEventListener: (
          type: "message",
          listener: (e: { data: unknown }) => void
        ) => void;
        removeEventListener: (
          type: "message",
          listener: (e: { data: unknown }) => void
        ) => void;
      };
    };
  }
}

let reqSeq = 1;
const pending = new Map<
  number,
  { resolve: (v: unknown) => void; reject: (e: Error) => void }
>();
const listeners = new Set<(ev: HostEvent) => void>();

function initListener() {
  const wv = window.chrome?.webview;
  if (!wv) return;
  wv.addEventListener("message", (event) => {
    try {
      const data =
        typeof event.data === "string" ? JSON.parse(event.data) : event.data;
      if (data && typeof data === "object" && "replyId" in data) {
        const id = Number((data as { replyId: number }).replyId);
        const slot = pending.get(id);
        if (slot) {
          pending.delete(id);
          if ((data as { ok?: boolean }).ok) {
            slot.resolve((data as { data?: unknown }).data);
          } else {
            slot.reject(
              new Error((data as { error?: string }).error || "操作失败")
            );
          }
        }
        return;
      }
      if (data && typeof data === "object" && "type" in data) {
        listeners.forEach((fn) => fn(data as HostEvent));
      }
    } catch {
      // ignore malformed messages
    }
  });
}

initListener();

export function onHostEvent(fn: (ev: HostEvent) => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function invoke<T = unknown>(
  cmd: string,
  payload: Record<string, unknown> = {}
): Promise<T> {
  const wv = window.chrome?.webview;
  if (!wv) {
    return Promise.resolve(undefined as T);
  }
  const id = reqSeq++;
  return new Promise<T>((resolve, reject) => {
    pending.set(id, {
      resolve: resolve as (v: unknown) => void,
      reject,
    });
    wv.postMessage(JSON.stringify({ id, cmd, payload }));
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error("请求超时"));
      }
    }, 30000);
  });
}
