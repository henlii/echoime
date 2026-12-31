// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
import { useEffect, useRef, useState } from "react";
import {
  Sparkles,
  Palette,
  Cpu,
  Mic,
  Wand2,
  Cloud,
  Info,
  RefreshCw,
  FolderOpen,
  Download,
  Trash2,
  Check,
  Copy,
  Send,
  ArrowUpCircle,
  X,
  ExternalLink,
} from "lucide-react";
import { ModelsView } from "./components/ModelsView";
import { TransferView } from "./components/TransferView";
import {
  AppSnapshot,
  DesktopConfig,
  TabId,
  WindowMode,
  invoke,
  onHostEvent,
} from "./bridge";
import {
  CollapsibleSection,
  HotkeyRecorder,
  PillButton,
  SegmentedControl,
  SelectInput,
  SettingCard,
  SettingRow,
  StatusBadge,
  TextInput,
  ToggleSwitch,
} from "./components/SettingUi";

const THEME_PREVIEWS: Record<
  string,
  { bg: string; border: string; text: string; hiBg: string; hiText: string; sub: string }
> = {
  auto: { bg: "#FFFFFF", border: "#E5E7EB", text: "#111827", hiBg: "#2563EB", hiText: "#FFFFFF", sub: "#6B7280" },
  echo_light: { bg: "#FFFFFF", border: "#E5E7EB", text: "#111827", hiBg: "#2563EB", hiText: "#FFFFFF", sub: "#6B7280" },
  echo_dark: { bg: "#1E222B", border: "#303645", text: "#F3F4F6", hiBg: "#3B82F6", hiText: "#FFFFFF", sub: "#9CA3AF" },
  echo_wechat: { bg: "#FFFFFF", border: "#E5E7EB", text: "#111827", hiBg: "#07C160", hiText: "#FFFFFF", sub: "#6B7280" },
  echo_wechat_dark: { bg: "#1E222B", border: "#303645", text: "#F3F4F6", hiBg: "#07C160", hiText: "#FFFFFF", sub: "#9CA3AF" },
};

const AI_ACTIONS = [
  { id: "builtin_translate_en", label: "翻译中英" },
  { id: "builtin_polish", label: "纠错顺句" },
  { id: "builtin_smart_reply", label: "AI 帮回" },
  { id: "builtin_summarize", label: "提炼要点" },
  { id: "builtin_formal", label: "更正式" },
  { id: "builtin_polite", label: "更委婉" },
  { id: "builtin_bullets", label: "整理成条" },
  { id: "builtin_translate_ja", label: "译日文" },
  { id: "builtin_direct_ask", label: "指令直出" },
];

const SECRET_CONFIG_KEYS = new Set<keyof DesktopConfig>([
  "serverPassword",
  "scPassword",
  "rimePassword",
  "asrApiKey",
  "llmApiKey",
]);

function fmtBytes(b: number): string {
  if (!b || b <= 0) return "0 B";
  if (b < 1024) return `${b} B`;
  if (b < 1048576) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / 1048576).toFixed(1)} MB`;
}

function fmtRelativeTime(ms?: number): string {
  if (!ms || ms <= 0) return "从未检查";
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return "刚刚";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  return `${Math.floor(diffSec / 86400)} 天前`;
}

function fmtDate(iso?: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString("zh-CN");
}

function CandidatePreview({
  themeId,
  darkMode,
  horizontal,
  fontSize,
  pageSize,
}: {
  themeId: string;
  darkMode: boolean;
  horizontal: boolean;
  fontSize: number;
  pageSize: number;
}) {
  const key =
    themeId === "auto" || themeId === "echo_auto"
      ? darkMode
        ? "echo_dark"
        : "echo_light"
      : themeId;
  const p = THEME_PREVIEWS[key] ?? THEME_PREVIEWS.echo_light;
  const allItems = ["你好", "拟好", "霓虹", "逆行", "泥猴", "你号", "尼豪", "腻好", "泥嚎"];
  const count = Math.min(Math.max(Math.round(pageSize) || 5, 3), 9);
  const items = allItems.slice(0, count);
  return (
    <div className="rounded-xl bg-[#EEF2F7] dark:bg-[#111318] p-3.5 flex items-center justify-center border border-[#E5E7EB] dark:border-[#262A34]">
      <div
        className="rounded-xl px-3.5 py-2.5 shadow-md transition-all"
        style={{
          backgroundColor: p.bg,
          border: `1px solid ${p.border}`,
          minWidth: horizontal ? 290 : 168,
        }}
      >
        <div className="text-[12px] mb-1.5 font-mono" style={{ color: p.sub }}>
          ni&apos;hao
        </div>
        <div
          className={
            horizontal
              ? "flex items-center gap-2 flex-wrap"
              : "flex flex-col gap-1"
          }
        >
          {items.map((w, idx) => (
            <span
              key={w}
              className="px-2 py-0.5 rounded-md transition-colors whitespace-nowrap"
              style={{
                fontSize: `${Math.min(Math.max(fontSize, 13), 20)}px`,
                backgroundColor: idx === 0 ? p.hiBg : "transparent",
                color: idx === 0 ? p.hiText : p.text,
                fontWeight: idx === 0 ? 600 : 400,
              }}
            >
              {idx + 1}. {w}
            </span>
          ))}
        </div>
      </div>
    </div>
  );
}

export default function App() {
  const [snap, setSnap] = useState<AppSnapshot | null>(null);
  const [cfg, setCfg] = useState<DesktopConfig | null>(null);
  const [tab, setTab] = useState<TabId>("appearance");
  const [syncSubTab, setSyncSubTab] = useState<"sync" | "transfer">("sync");
  const [wizardStep, setWizardStep] = useState(0);
  const [transferPeerId, setTransferPeerId] = useState<string | null>(null);
  const [toast, setToast] = useState<{ id: number; text: string } | null>(null);
  const toastIdRef = useRef(0);
  const dirtyConfigKeysRef = useRef<Map<keyof DesktopConfig, number>>(new Map());
  const dirtyEditSeqRef = useRef<number>(0);
  const [phraseCode, setPhraseCode] = useState("");
  const [phraseText, setPhraseText] = useState("");
  const [aiInput, setAiInput] = useState("");
  const [aiOutput, setAiOutput] = useState("");
  const [aiStyle, setAiStyle] = useState("auto");
  const [includeCloudKeys, setIncludeCloudKeys] = useState(false);

  const showToast = (msg: string) => {
    if (!msg) return;
    toastIdRef.current += 1;
    setToast({ id: toastIdRef.current, text: msg });
  };

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 2200);
    return () => clearTimeout(t);
  }, [toast]);

  useEffect(() => {
    const off = onHostEvent((ev) => {
      if (ev.type === "snapshot") {
        const next = ev.payload as AppSnapshot;
        setSnap(next);
        setCfg((prev) => {
          if (!prev) return next.config;
          const merged: DesktopConfig = { ...prev };
          const dirty = dirtyConfigKeysRef.current;
          for (const key of Object.keys(next.config) as (keyof DesktopConfig)[]) {
            if (SECRET_CONFIG_KEYS.has(key)) {
              continue;
            }
            if (!dirty.has(key)) {
              (merged as unknown as Record<string, unknown>)[key] = next.config[key];
            } else if (next.config[key] === prev[key]) {
              dirty.delete(key);
            }
          }
          return merged;
        });
        if (next.aiOutputText) setAiOutput(next.aiOutputText);
      } else if (ev.type === "toast") {
        showToast(String(ev.payload ?? ""));
      } else if (ev.type === "navigate") {
        const p = ev.payload as { tab?: TabId; subTab?: "sync" | "transfer"; refreshAi?: boolean; peerNodeId?: string };
        if (p?.peerNodeId) setTransferPeerId(p.peerNodeId);
        if (p?.tab) setTab(p.tab);
        if (p?.subTab) setSyncSubTab(p.subTab);
        if (p?.refreshAi) {
          invoke<AppSnapshot>("get_snapshot").then((s) => {
            if (s) {
              setSnap(s);
              setAiInput(s.aiInputText || "");
              setAiOutput(s.aiOutputText || "");
            }
          });
        }
      } else if (ev.type === "ai_chunk") {
        setAiOutput(String(ev.payload ?? ""));
      }
    });

    invoke<AppSnapshot>("ui_ready").then((s) => {
      if (s) {
        setSnap(s);
        setCfg(s.config);
        setAiInput(s.aiInputText || "");
        setAiOutput(s.aiOutputText || "");
      }
    });
    return off;
  }, []);

  const darkMode = snap?.darkMode ?? false;
  useEffect(() => {
    document.documentElement.classList.toggle("dark", darkMode);
  }, [darkMode]);

  const mode: WindowMode = snap?.windowMode ?? "settings";

  const clearDirtyKeys = (keys: (keyof DesktopConfig)[], upToSeq: number) => {
    for (const k of keys) {
      const recorded = dirtyConfigKeysRef.current.get(k);
      if (recorded !== undefined && recorded <= upToSeq) {
        dirtyConfigKeysRef.current.delete(k);
      }
    }
  };

  const patchCfg = (patch: Partial<DesktopConfig>) => {
    const seq = ++dirtyEditSeqRef.current;
    for (const k of Object.keys(patch) as (keyof DesktopConfig)[]) {
      dirtyConfigKeysRef.current.set(k, seq);
    }
    setCfg((prev) => (prev ? { ...prev, ...patch } : prev));
  };

  const saveAppearance = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    const saveSeq = dirtyEditSeqRef.current;
    setCfg(merged);
    await invoke("save_appearance", {
      imeThemeId: merged.imeThemeId,
      imeHorizontal: merged.imeHorizontal,
      imeFontSize: merged.imeFontSize,
      imeShowFloatingBar: merged.imeShowFloatingBar,
      imeShowModePill: merged.imeShowModePill,
      fontFace: merged.fontFace,
      cornerRadius: merged.cornerRadius,
      roundCorner: merged.roundCorner,
      borderWidth: merged.borderWidth,
      pageSize: merged.pageSize,
      switchKey: merged.switchKey,
      shiftMode: merged.shiftMode,
      pageCommaPeriod: merged.pageCommaPeriod,
      tradToggleHotkey: merged.tradToggleHotkey,
      punctToggleHotkey: merged.punctToggleHotkey,
    });
    clearDirtyKeys([
      "imeThemeId",
      "imeHorizontal",
      "imeFontSize",
      "imeShowFloatingBar",
      "imeShowModePill",
      "fontFace",
      "cornerRadius",
      "roundCorner",
      "borderWidth",
      "pageSize",
      "switchKey",
      "shiftMode",
      "pageCommaPeriod",
      "tradToggleHotkey",
      "punctToggleHotkey",
    ], saveSeq);
  };

  const saveInputSettings = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    const saveSeq = dirtyEditSeqRef.current;
    setCfg(merged);
    await invoke("save_input_settings", {
      inputSchema: merged.inputSchema,
      enableCorrection: merged.enableCorrection,
      imeEmojiEnabled: merged.imeEmojiEnabled,
      imeAutoSpaceCnEn: merged.imeAutoSpaceCnEn,
      imeAutoConvertSymbol: merged.imeAutoConvertSymbol,
      imeAutoPairPunct: merged.imeAutoPairPunct,
      imeRememberAppMode: merged.imeRememberAppMode,
      offlinePrivacyMode: merged.offlinePrivacyMode,
      fuzzyZhChSh: merged.fuzzyZhChSh,
      fuzzyLN: merged.fuzzyLN,
      fuzzyFH: merged.fuzzyFH,
      fuzzyRL: merged.fuzzyRL,
      fuzzyAnAng: merged.fuzzyAnAng,
      fuzzyEnEng: merged.fuzzyEnEng,
      fuzzyInIng: merged.fuzzyInIng,
      fuzzyIanIang: merged.fuzzyIanIang,
      fuzzyUanUang: merged.fuzzyUanUang,
    });
    clearDirtyKeys([
      "inputSchema",
      "enableCorrection",
      "imeEmojiEnabled",
      "imeAutoSpaceCnEn",
      "imeAutoConvertSymbol",
      "imeAutoPairPunct",
      "imeRememberAppMode",
      "offlinePrivacyMode",
      "fuzzyZhChSh",
      "fuzzyLN",
      "fuzzyFH",
      "fuzzyRL",
      "fuzzyAnAng",
      "fuzzyEnEng",
      "fuzzyInIng",
      "fuzzyIanIang",
      "fuzzyUanUang",
    ], saveSeq);
  };

  const saveModelConfig = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    const saveSeq = dirtyEditSeqRef.current;
    setCfg(merged);
    await invoke("save_model_config", {
      voiceHotkey: merged.voiceHotkey,
      aiHotkey: merged.aiHotkey,
      clipboardHotkey: merged.clipboardHotkey,
      asrMode: merged.asrMode,
      asrPrimaryUrl: merged.asrPrimaryUrl,
      asrBackupUrl: merged.asrBackupUrl,
      asrApiKey: merged.asrApiKey,
      asrModel: merged.asrModel,
      asrLanguage: merged.asrLanguage,
      offlineAsrModelId: merged.offlineAsrModelId,
      offlineAsrCliPath: merged.offlineAsrCliPath,
      llmPostProcessEnabled: merged.llmPostProcessEnabled,
      llmPrimaryUrl: merged.llmPrimaryUrl,
      llmBackupUrl: merged.llmBackupUrl,
      llmApiKey: merged.llmApiKey,
      llmModel: merged.llmModel,
      modelMirrorPrefix: merged.modelMirrorPrefix,
    });
    clearDirtyKeys([
      "voiceHotkey",
      "aiHotkey",
      "clipboardHotkey",
      "asrMode",
      "asrPrimaryUrl",
      "asrBackupUrl",
      "asrApiKey",
      "asrModel",
      "asrLanguage",
      "offlineAsrModelId",
      "offlineAsrCliPath",
      "llmPostProcessEnabled",
      "llmPrimaryUrl",
      "llmBackupUrl",
      "llmApiKey",
      "llmModel",
      "modelMirrorPrefix",
    ], saveSeq);
  };

  const saveSyncConfig = async () => {
    if (!cfg) return;
    const saveSeq = dirtyEditSeqRef.current;
    await invoke("save_sync_config", {
      serverPrimaryUrl: cfg.serverPrimaryUrl,
      serverBackupUrl: cfg.serverBackupUrl,
      serverUsername: cfg.serverUsername,
      serverPassword: cfg.serverPassword,
      useSeparateEndpoints: cfg.useSeparateEndpoints,
      scEnabled: cfg.scEnabled,
      scPrimaryUrl: cfg.scPrimaryUrl,
      scBackupUrl: cfg.scBackupUrl,
      scUsername: cfg.scUsername,
      scPassword: cfg.scPassword,
      rimeEnabled: cfg.rimeEnabled,
      rimePrimaryUrl: cfg.rimePrimaryUrl,
      rimeBackupUrl: cfg.rimeBackupUrl,
      rimeUsername: cfg.rimeUsername,
      rimePassword: cfg.rimePassword,
      displayName: cfg.displayName,
      deviceId: cfg.deviceId,
      rimeSyncIntervalMin: cfg.rimeSyncIntervalMin,
      downloadsDir: cfg.downloadsDir,
    });
    clearDirtyKeys([
      "serverPrimaryUrl",
      "serverBackupUrl",
      "serverUsername",
      "serverPassword",
      "useSeparateEndpoints",
      "scEnabled",
      "scPrimaryUrl",
      "scBackupUrl",
      "scUsername",
      "scPassword",
      "rimeEnabled",
      "rimePrimaryUrl",
      "rimeBackupUrl",
      "rimeUsername",
      "rimePassword",
      "displayName",
      "deviceId",
      "rimeSyncIntervalMin",
      "downloadsDir",
    ], saveSeq);
  };

  const saveUpdatePrefs = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    const saveSeq = dirtyEditSeqRef.current;
    setCfg(merged);
    await invoke("save_update_config", {
      autoUpdate: merged.autoUpdate,
      updateManifestUrl: merged.updateManifestUrl,
    });
    clearDirtyKeys(["autoUpdate", "updateManifestUrl"], saveSeq);
  };

  if (!snap || !cfg) {
    return (
      <div className="h-full flex items-center justify-center bg-[#F5F6F8] dark:bg-[#14161B] text-[#6B7280] text-sm">
        正在加载 EchoIME…
      </div>
    );
  }

  if (mode === "transfer") {
    return (
      <TransferView
        snap={snap}
        initialPeerId={transferPeerId}
        toastText={toast?.text ?? null}
      />
    );
  }

  // ==================== 独立配置向导窗口（680×560，无侧边栏） ====================
  if (mode === "wizard") {
    const steps = ["1. 启用输入法", "2. 外观与浮窗", "3. 语音与 AI", "4. 云同步"];
    return (
      <div className="h-full flex flex-col bg-[#F5F6F8] dark:bg-[#14161B] text-[#111827] dark:text-[#F3F4F6]">
        {/* 顶部欢迎头与步骤条 */}
        <header className="px-6 pt-5 pb-4 bg-white dark:bg-[#1E2128] border-b border-[#ECEEF2] dark:border-[#2B2F3A]">
          <div className="flex items-center justify-between mb-3.5">
            <div className="flex items-center gap-3">
              <div className="w-9 h-9 rounded-xl bg-[#2563EB] flex items-center justify-center text-white font-bold">
                <Sparkles className="w-5 h-5" />
              </div>
              <div>
                <h1 className="text-[16px] font-semibold">欢迎使用 EchoIME 输入法</h1>
                <p className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF]">
                  4 步快速完成基础配置，之后随时可在设置菜单第一项重新打开
                </p>
              </div>
            </div>
            <span className="shrink-0 whitespace-nowrap text-[11.5px] px-2.5 py-1 rounded-full bg-[#EFF6FF] dark:bg-[#1E293B] text-[#2563EB] dark:text-[#60A5FA] font-medium">
              v{snap.appVersion}
            </span>
          </div>
          <div className="grid grid-cols-4 gap-2">
            {steps.map((label, idx) => (
              <button
                key={label}
                type="button"
                onClick={() => setWizardStep(idx)}
                className={`py-1.5 px-2 rounded-lg text-[12.5px] font-medium whitespace-nowrap truncate transition-colors cursor-pointer ${
                  wizardStep === idx
                    ? "bg-[#2563EB] text-white"
                    : idx < wizardStep
                    ? "bg-[#EFF6FF] dark:bg-[#1E293B] text-[#2563EB] dark:text-[#60A5FA]"
                    : "bg-[#F3F4F6] dark:bg-[#262A34] text-[#6B7280] dark:text-[#9CA3AF]"
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        </header>

        {toast && (
          <div
            key={toast.id}
            className="fixed bottom-16 right-6 z-50 pointer-events-none px-4 py-2 rounded-lg shadow-lg bg-[#111827]/92 dark:bg-[#F3F4F6]/95 text-white dark:text-[#111827] text-[12.5px] font-medium"
          >
            {toast.text}
          </div>
        )}

        <main className="flex-1 overflow-y-auto p-6 space-y-4">
          {wizardStep === 0 && (
            <SettingCard title="启用并切换到 EchoIME 输入法">
              <div className="p-5 space-y-4">
                <div className="flex flex-wrap gap-2">
                  <StatusBadge
                    ok={snap.tsfRegistered}
                    label={snap.tsfRegistered ? "系统输入法（TSF）已注册" : "系统输入法（TSF）未注册"}
                  />
                  <StatusBadge
                    ok={snap.builtinImeReady}
                    label={snap.builtinImeReady ? "内置拼音引擎已就绪" : "词库引擎初始化中"}
                  />
                </div>
                <div className="rounded-lg bg-[#F8FAFC] dark:bg-[#242832] p-3.5 text-[12.5px] text-[#4B5563] dark:text-[#D1D5DB] space-y-1.5 leading-relaxed">
                  <div>1. 按 <kbd className="px-1.5 py-0.5 rounded bg-white dark:bg-[#1E2128] border border-[#E5E7EB] dark:border-[#343946] text-[11.5px]">Win + Space</kbd> 切换到「EchoIME 输入法」。</div>
                  <div>2. 任务栏右下角会显示钴蓝「中」或石板灰「英」图标：左键切中英，右键打开全部菜单。</div>
                  <div>3. 右键候选词可直接删除误学错词；已默认开启智能拼写纠错与按应用记住中英文状态。</div>
                </div>
                <div className="flex flex-wrap gap-2">
                  <PillButton
                    variant="primary"
                    onClick={() => invoke("set_default_ime")}
                  >
                    设为系统默认输入法
                  </PillButton>
                  <PillButton onClick={() => invoke("refresh_status")}>
                    <RefreshCw className="w-3.5 h-3.5" /> 刷新检测
                  </PillButton>
                  <PillButton onClick={() => invoke("open_win_keyboard")}>
                    <ExternalLink className="w-3.5 h-3.5" /> 打开 Windows 键盘设置
                  </PillButton>
                </div>
              </div>
            </SettingCard>
          )}

          {wizardStep === 1 && (
            <div className="space-y-4">
              <CandidatePreview
                themeId={cfg.imeThemeId}
                darkMode={darkMode}
                horizontal={cfg.imeHorizontal}
                fontSize={cfg.imeFontSize}
                pageSize={cfg.pageSize}
              />
              <SettingCard>
                <SettingRow label="候选窗配色">
                  <SelectInput
                    value={cfg.imeThemeId}
                    onChange={(v) => saveAppearance({ imeThemeId: v })}
                    options={[
                      { value: "auto", label: "跟随系统深浅色" },
                      { value: "echo_light", label: "钴蓝浅色" },
                      { value: "echo_dark", label: "钴蓝深色" },
                      { value: "echo_wechat", label: "微信浅色" },
                      { value: "echo_wechat_dark", label: "微信深色" },
                    ]}
                  />
                </SettingRow>
                <SettingRow label="候选窗横排显示">
                  <ToggleSwitch
                    checked={cfg.imeHorizontal}
                    onChange={(v) => saveAppearance({ imeHorizontal: v })}
                  />
                </SettingRow>
                <SettingRow label="显示悬浮迷你状态栏">
                  <ToggleSwitch
                    checked={cfg.imeShowFloatingBar}
                    onChange={(v) => saveAppearance({ imeShowFloatingBar: v })}
                  />
                </SettingRow>
                <SettingRow label="切中英时显示光标旁胶囊">
                  <ToggleSwitch
                    checked={cfg.imeShowModePill}
                    onChange={(v) => saveAppearance({ imeShowModePill: v })}
                  />
                </SettingRow>
              </SettingCard>
            </div>
          )}

          {wizardStep === 2 && (
            <SettingCard
              title="语音输入、离线模型与 AI 助手（可选）"
              subtitle="不配置也可完整使用本地拼音打字与本地剪贴板历史"
            >
              <SettingRow label="语音识别模式" desc="支持在线 OpenAI 兼容接口或本地离线模型">
                <SegmentedControl
                  value={cfg.asrMode === "offline" ? "offline" : "online"}
                  onChange={(v) => saveModelConfig({ asrMode: v })}
                  options={[
                    { value: "online", label: "在线 API" },
                    { value: "offline", label: "离线端侧" },
                  ]}
                />
              </SettingRow>
              <SettingRow
                label="在线模型与服务商（Provider）"
                desc={`当前大模型：${snap.activeLlmSummary || "未配置"} · 语音：${snap.activeAsrSummary || "未配置"}`}
              >
                <PillButton
                  onClick={() => invoke("open_settings_tab", { tab: "models" })}
                >
                  前往配置服务商
                </PillButton>
              </SettingRow>
            </SettingCard>
          )}

          {wizardStep === 3 && (
            <SettingCard
              title="跨设备云同步（可选）"
              subtitle="填写统一后端即可同步剪贴板、Rime 词库与互传文件，跳过不影响本地使用"
            >
              <div className="p-5 space-y-3">
                <TextInput
                  value={cfg.serverPrimaryUrl}
                  onChange={(v) => patchCfg({ serverPrimaryUrl: v })}
                  placeholder="统一后端主地址（如 https://sync.example.com）"
                />
                <div className="grid grid-cols-2 gap-3">
                  <TextInput
                    value={cfg.serverUsername}
                    onChange={(v) => patchCfg({ serverUsername: v })}
                    placeholder="用户名"
                  />
                  <TextInput
                    type="password"
                    value={cfg.serverPassword}
                    onChange={(v) => patchCfg({ serverPassword: v })}
                    placeholder="密码"
                  />
                </div>
                <div className="flex items-center gap-6 pt-1">
                  <label className="flex items-center gap-2 text-[13px] cursor-pointer">
                    <ToggleSwitch
                      checked={cfg.scEnabled}
                      onChange={(v) => patchCfg({ scEnabled: v })}
                    />
                    剪贴板同步
                  </label>
                  <label className="flex items-center gap-2 text-[13px] cursor-pointer">
                    <ToggleSwitch
                      checked={cfg.rimeEnabled}
                      onChange={(v) => patchCfg({ rimeEnabled: v })}
                    />
                    词库同步
                  </label>
                </div>
                <div className="flex gap-2 pt-1">
                  <PillButton onClick={() => invoke("test_server")}>
                    测试连接
                  </PillButton>
                  <PillButton variant="primary" onClick={saveSyncConfig}>
                    保存同步配置
                  </PillButton>
                </div>
              </div>
            </SettingCard>
          )}
        </main>

        {/* 底部操作条 */}
        <footer className="px-6 py-3.5 bg-white dark:bg-[#1E2128] border-t border-[#ECEEF2] dark:border-[#2B2F3A] flex items-center justify-between">
          <div>
            {wizardStep > 0 && (
              <PillButton onClick={() => setWizardStep((s) => s - 1)}>
                上一步
              </PillButton>
            )}
          </div>
          <div className="flex items-center gap-2.5">
            <PillButton
              variant="ghost"
              onClick={() => invoke("complete_wizard", { openSettings: false })}
            >
              跳过引导
            </PillButton>
            {wizardStep < 3 ? (
              <PillButton
                variant="primary"
                onClick={() => setWizardStep((s) => s + 1)}
              >
                下一步
              </PillButton>
            ) : (
              <PillButton
                variant="primary"
                onClick={() => invoke("complete_wizard", { openSettings: false })}
              >
                <Check className="w-4 h-4" /> 完成并开始使用
              </PillButton>
            )}
          </div>
        </footer>
      </div>
    );
  }

  // ==================== 设置中心窗口（1020×700，微信极简风 6 栏） ====================
  const navItems: {
    id: TabId;
    label: string;
    icon: typeof Palette;
    badge?: boolean;
  }[] = [
    { id: "appearance", label: "常用与外观", icon: Palette },
    { id: "input", label: "输入与词库", icon: Sparkles },
    { id: "models", label: "模型配置", icon: Cpu },
    { id: "voice", label: "语音与快捷键", icon: Mic },
    { id: "ai", label: "AI 助手", icon: Wand2 },
    { id: "sync", label: "同步与互传", icon: Cloud },
    { id: "about", label: "关于与更新", icon: Info, badge: !!snap.availableUpdate },
  ];

  return (
    <div className="h-full flex bg-[#F5F6F8] dark:bg-[#14161B] text-[#111827] dark:text-[#F3F4F6]">
      {/* 左侧窄导航 */}
      <aside className="w-[208px] shrink-0 bg-white dark:bg-[#1E2128] border-r border-[#ECEEF2] dark:border-[#2B2F3A] flex flex-col p-3.5">
        <div className="flex items-center gap-2.5 px-2 py-2 mb-3">
          <div className="w-8 h-8 rounded-lg bg-[#2563EB] flex items-center justify-center text-white font-bold">
            <Sparkles className="w-4 h-4" />
          </div>
          <div className="min-w-0">
            <div className="text-[15px] font-semibold leading-tight">EchoIME</div>
            <div className="text-[11px] text-[#6B7280] dark:text-[#9CA3AF]">
              独立输入法 v{snap.appVersion}
            </div>
          </div>
        </div>

        <nav className="space-y-1 flex-1">
          {/* 第 1 项：配置引导（点击弹出独立向导窗口） */}
          <button
            type="button"
            onClick={() => invoke("open_wizard")}
            className="w-full flex items-center gap-2.5 px-3 py-2 rounded-lg text-[13.5px] font-medium text-[#2563EB] dark:text-[#60A5FA] bg-[#EFF6FF]/70 dark:bg-[#1E293B]/70 hover:bg-[#EFF6FF] dark:hover:bg-[#1E293B] transition-colors cursor-pointer mb-2"
          >
            <Sparkles className="w-4 h-4 shrink-0" />
            <span>配置引导</span>
          </button>

          {navItems.map((item) => {
            const Icon = item.icon;
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`w-full flex items-center justify-between px-3 py-2 rounded-lg text-[13.5px] transition-colors cursor-pointer ${
                  active
                    ? "bg-[#F1F5F9] dark:bg-[#262B36] text-[#111827] dark:text-white font-semibold"
                    : "text-[#4B5563] dark:text-[#9CA3AF] hover:bg-[#F8FAFC] dark:hover:bg-[#232732]"
                }`}
              >
                <span className="flex items-center gap-2.5">
                  <Icon
                    className={`w-4 h-4 ${
                      active ? "text-[#2563EB] dark:text-[#60A5FA]" : ""
                    }`}
                  />
                  {item.label}
                </span>
                {item.badge && (
                  <span className="w-2 h-2 rounded-full bg-[#EF4444]" />
                )}
              </button>
            );
          })}
        </nav>
      </aside>

      {/* 右侧主内容区 */}
      <main className="flex-1 flex flex-col min-w-0 overflow-hidden">
        {/* 顶部全局更新提示横幅（关于页不重复显示，平时自动隐藏） */}
        {snap.availableUpdate && tab !== "about" && (
          <div className="px-6 py-2 bg-[#EFF6FF] dark:bg-[#1B2538] border-b border-[#DBEAFE] dark:border-[#263552] flex items-center justify-between gap-3">
            <div className="min-w-0 flex items-center gap-2 text-[13px] text-[#1D4ED8] dark:text-[#93C5FD]">
              <ArrowUpCircle className="w-4 h-4 shrink-0" />
              <span className="truncate">
                发现新版本 <strong>v{snap.availableUpdate.version}</strong>
              </span>
            </div>
            <div className="shrink-0 flex items-center gap-2">
              <PillButton
                variant="primary"
                className="h-7 px-3 text-[12px]"
                onClick={() => setTab("about")}
              >
                {snap.updateDownload
                  ? `下载中 ${Math.round(snap.updateDownload.ratio * 100)}%`
                  : "查看升级"}
              </PillButton>
              {!snap.updateDownload && (
                <button
                  type="button"
                  onClick={() => invoke("skip_update")}
                  className="p-1 rounded hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280] cursor-pointer"
                  title="跳过此版本"
                >
                  <X className="w-4 h-4" />
                </button>
              )}
            </div>
          </div>
        )}

        {toast && (
          <div
            key={toast.id}
            className="fixed bottom-5 right-6 z-50 pointer-events-none px-4 py-2 rounded-lg shadow-lg bg-[#111827]/92 dark:bg-[#F3F4F6]/95 text-white dark:text-[#111827] text-[12.5px] font-medium"
          >
            {toast.text}
          </div>
        )}

        <div className="flex-1 overflow-y-auto p-6 space-y-4">
          {/* Tab 1: 常用与外观 */}
          {tab === "appearance" && (
            <>
              {!snap.tsfRegistered && (
                <div className="rounded-xl px-4 py-2.5 bg-amber-50 dark:bg-amber-950/30 border border-amber-200 dark:border-amber-800/50 flex items-center justify-between gap-3">
                  <span className="text-[12.5px] text-amber-800 dark:text-amber-200">
                    系统输入法尚未注册，请刷新检测或在 Windows 键盘设置中启用 EchoIME
                  </span>
                  <div className="shrink-0 flex items-center gap-2">
                    <PillButton onClick={() => invoke("refresh_status")}>
                      <RefreshCw className="w-3.5 h-3.5" /> 刷新
                    </PillButton>
                    <PillButton onClick={() => invoke("open_win_keyboard")}>
                      <ExternalLink className="w-3.5 h-3.5" /> 键盘设置
                    </PillButton>
                  </div>
                </div>
              )}

              <CandidatePreview
                themeId={cfg.imeThemeId}
                darkMode={darkMode}
                horizontal={cfg.imeHorizontal}
                fontSize={cfg.imeFontSize}
                pageSize={cfg.pageSize}
              />

              <SettingCard title="外观与浮窗">
                <SettingRow label="主题风格" desc="跟随系统深浅色或固定配色">
                  <SelectInput
                    value={cfg.imeThemeId}
                    onChange={(v) => saveAppearance({ imeThemeId: v })}
                    options={[
                      { value: "auto", label: "跟随系统" },
                      { value: "echo_light", label: "钴蓝浅色" },
                      { value: "echo_dark", label: "钴蓝深色" },
                      { value: "echo_wechat", label: "微信浅色" },
                      { value: "echo_wechat_dark", label: "微信深色" },
                    ]}
                  />
                </SettingRow>
                <SettingRow label="候选词排布">
                  <SegmentedControl
                    value={cfg.imeHorizontal ? "h" : "v"}
                    onChange={(v) => saveAppearance({ imeHorizontal: v === "h" })}
                    options={[
                      { value: "h", label: "横排" },
                      { value: "v", label: "竖排" },
                    ]}
                  />
                </SettingRow>
                <SettingRow label={`候选字号（${cfg.imeFontSize} px）`}>
                  <input
                    type="range"
                    min={13}
                    max={24}
                    value={cfg.imeFontSize}
                    onChange={(e) =>
                      patchCfg({ imeFontSize: Number(e.target.value) })
                    }
                    onPointerUp={(e) =>
                      saveAppearance({
                        imeFontSize: Number((e.target as HTMLInputElement).value),
                      })
                    }
                    onKeyUp={(e) =>
                      saveAppearance({
                        imeFontSize: Number((e.target as HTMLInputElement).value),
                      })
                    }
                    className="w-36 accent-[#2563EB] cursor-pointer"
                  />
                </SettingRow>
                <SettingRow label="每页候选词数量">
                  <SelectInput
                    value={String(cfg.pageSize)}
                    onChange={(v) => saveAppearance({ pageSize: Number(v) })}
                    options={[3, 4, 5, 6, 7, 8, 9].map((n) => ({
                      value: String(n),
                      label: `${n} 个`,
                    }))}
                  />
                </SettingRow>
                <SettingRow label="显示悬浮迷你状态栏" desc="可拖拽到屏幕任意位置">
                  <ToggleSwitch
                    checked={cfg.imeShowFloatingBar}
                    onChange={(v) => saveAppearance({ imeShowFloatingBar: v })}
                  />
                </SettingRow>
                <SettingRow label="切中英时显示光标旁胶囊">
                  <ToggleSwitch
                    checked={cfg.imeShowModePill}
                    onChange={(v) => saveAppearance({ imeShowModePill: v })}
                  />
                </SettingRow>
              </SettingCard>

              <CollapsibleSection title="高级外观" subtitle="自定义候选窗口字体">
                <SettingRow label="候选字体名称">
                  <div className="flex items-center gap-2">
                    <TextInput
                      className="w-48"
                      value={cfg.fontFace}
                      onChange={(v) => patchCfg({ fontFace: v })}
                    />
                    <PillButton variant="primary" onClick={() => saveAppearance()}>
                      保存
                    </PillButton>
                  </div>
                </SettingRow>
              </CollapsibleSection>
            </>
          )}

          {/* Tab 2: 输入与常用语 */}
          {tab === "input" && (
            <>
              <SettingCard title="拼音与智能辅助">
                <SettingRow label="拼音输入方案" desc="全拼或主流双拼，修改即时生效">
                  <SelectInput
                    value={cfg.inputSchema || "rime_ice"}
                    onChange={(v) => saveInputSettings({ inputSchema: v })}
                    options={[
                      { value: "rime_ice", label: "全拼（默认）" },
                      { value: "double_pinyin_flypy", label: "小鹤双拼" },
                      { value: "double_pinyin", label: "自然码双拼" },
                      { value: "double_pinyin_mspy", label: "微软双拼" },
                      { value: "double_pinyin_sogou", label: "搜狗双拼" },
                      { value: "double_pinyin_abc", label: "智能 ABC 双拼" },
                      { value: "double_pinyin_jiajia", label: "拼音加加双拼" },
                      { value: "double_pinyin_ziguang", label: "紫光双拼" },
                    ]}
                  />
                </SettingRow>
                <SettingRow
                  label="拼音智能纠错"
                  desc="支持邻键误触、错序与漏打，默认开启"
                >
                  <ToggleSwitch
                    checked={cfg.enableCorrection !== false}
                    onChange={(v) => saveInputSettings({ enableCorrection: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="Emoji 表情联想"
                  desc="输入常用词时在候选中提示对应表情"
                >
                  <ToggleSwitch
                    checked={cfg.imeEmojiEnabled}
                    onChange={(v) => saveInputSettings({ imeEmojiEnabled: v })}
                  />
                </SettingRow>
                <SettingRow label="中英文之间自动加空格">
                  <ToggleSwitch
                    checked={cfg.imeAutoSpaceCnEn}
                    onChange={(v) => saveInputSettings({ imeAutoSpaceCnEn: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="符号自动转换"
                  desc="数字间部分符号处理为英文标点，例如 12：00 替换为 12:00"
                >
                  <ToggleSwitch
                    checked={cfg.imeAutoConvertSymbol !== false}
                    onChange={(v) => saveInputSettings({ imeAutoConvertSymbol: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="符号自动补全"
                  desc="自动补全成对符号的右半部分，例如输入左括号（ 时，将自动补全右括号 ）"
                >
                  <ToggleSwitch
                    checked={cfg.imeAutoPairPunct !== false}
                    onChange={(v) => saveInputSettings({ imeAutoPairPunct: v })}
                  />
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="分类词库"
                subtitle={`已启用 ${(snap.dictPacks ?? []).filter((p) => p.enabled).length} 个分类 · ${
                  cfg.dictAutoUpdate !== false ? "自动更新" : "手动更新"
                }${snap.dictStatus ? ` · ${snap.dictStatus}` : ""}`}
              >
                <SettingRow
                  label="自动更新分类词库"
                  desc="定期静默拉取已启用分类的新词，不打断打字"
                >
                  <div className="flex items-center gap-2.5">
                    <PillButton
                      disabled={!!snap.dictSyncing}
                      onClick={() => invoke("refresh_dict_packs")}
                    >
                      <RefreshCw
                        className={`w-3.5 h-3.5 ${snap.dictSyncing ? "animate-spin" : ""}`}
                      />
                      {snap.dictSyncing ? "检查中…" : "检查更新"}
                    </PillButton>
                    <ToggleSwitch
                      checked={cfg.dictAutoUpdate !== false}
                      onChange={async (v) => {
                        patchCfg({ dictAutoUpdate: v });
                        const saveSeq = dirtyEditSeqRef.current;
                        try {
                          await invoke("save_dict_config", {
                            dictAutoUpdate: v,
                            dictManifestUrl: cfg.dictManifestUrl ?? "",
                          });
                          clearDirtyKeys(["dictAutoUpdate", "dictManifestUrl"], saveSeq);
                        } catch (err) {
                          showToast(
                            err instanceof Error ? err.message : String(err || "保存词库设置失败")
                          );
                        }
                      }}
                    />
                  </div>
                </SettingRow>
                {(snap.dictPacks ?? []).map((pack) => (
                  <SettingRow
                    key={pack.id}
                    label={pack.name}
                    desc={
                      pack.downloading
                        ? "正在下载并校验词库…"
                        : `${pack.description}${
                            pack.wordCount > 0 ? ` · ${pack.wordCount} 词` : ""
                          }${pack.installed ? " · 已安装" : ""}`
                    }
                  >
                    <ToggleSwitch
                      checked={pack.enabled}
                      onChange={(v) =>
                        invoke("toggle_dict_pack", { id: pack.id, enabled: v })
                      }
                    />
                  </SettingRow>
                ))}
                <SettingRow label="自定义词库清单 URL" desc="留空默认使用官方滚动词库">
                  <div className="flex items-center gap-2">
                    <TextInput
                      className="w-60"
                      value={cfg.dictManifestUrl ?? ""}
                      onChange={(v) => patchCfg({ dictManifestUrl: v })}
                      placeholder="https://example.com/dict-manifest.json"
                    />
                    <PillButton
                      variant="primary"
                      onClick={() => {
                        const saveSeq = dirtyEditSeqRef.current;
                        invoke("save_dict_config", {
                          dictAutoUpdate: cfg.dictAutoUpdate !== false,
                          dictManifestUrl: cfg.dictManifestUrl ?? "",
                        })
                          .then(() =>
                            clearDirtyKeys(["dictAutoUpdate", "dictManifestUrl"], saveSeq)
                          )
                          .catch((err) =>
                            showToast(
                              err instanceof Error ? err.message : String(err || "保存词库设置失败")
                            )
                          );
                      }}
                    >
                      保存
                    </PillButton>
                  </div>
                </SettingRow>
              </CollapsibleSection>

              <CollapsibleSection
                title="模糊音与高级输入"
                subtitle="按应用记忆中英文、离线隐私模式与模糊音"
              >
                <SettingRow
                  label="按应用记住中英文状态"
                  desc="终端与代码编辑器首次默认英文，切换后自动记忆"
                >
                  <ToggleSwitch
                    checked={cfg.imeRememberAppMode !== false}
                    onChange={(v) => saveInputSettings({ imeRememberAppMode: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="单机纯离线隐私模式"
                  desc="暂停云同步与后台联网检查，仅保留本地输入与离线语音"
                >
                  <ToggleSwitch
                    checked={cfg.offlinePrivacyMode}
                    onChange={(v) => saveInputSettings({ offlinePrivacyMode: v })}
                  />
                </SettingRow>
                <div className="p-5 grid grid-cols-3 gap-2.5 text-[13px]">
                  {(
                    [
                      ["fuzzyZhChSh", "z/c/s ↔ zh/ch/sh"],
                      ["fuzzyLN", "l ↔ n"],
                      ["fuzzyFH", "f ↔ h"],
                      ["fuzzyRL", "r ↔ l"],
                      ["fuzzyAnAng", "an ↔ ang"],
                      ["fuzzyEnEng", "en ↔ eng"],
                      ["fuzzyInIng", "in ↔ ing"],
                      ["fuzzyIanIang", "ian ↔ iang"],
                      ["fuzzyUanUang", "uan ↔ uang"],
                    ] as const
                  ).map(([key, label]) => (
                    <label
                      key={key}
                      className="flex items-center gap-2 px-3 py-2 rounded-lg bg-[#F8FAFC] dark:bg-[#242832] border border-[#ECEEF2] dark:border-[#2E3340] cursor-pointer"
                    >
                      <input
                        type="checkbox"
                        checked={!!cfg[key]}
                        onChange={(e) => saveInputSettings({ [key]: e.target.checked })}
                      />
                      <span>{label}</span>
                    </label>
                  ))}
                </div>
              </CollapsibleSection>

              <SettingCard
                title="自定义常用语"
                subtitle="为邮箱、地址或常用回复设置简码，打简码置顶出候选"
              >
                <div className="p-5 space-y-3">
                  <div className="grid grid-cols-[120px_1fr_auto] gap-2 items-center">
                    <TextInput
                      value={phraseCode}
                      onChange={setPhraseCode}
                      placeholder="简码（如 yx）"
                    />
                    <TextInput
                      value={phraseText}
                      onChange={setPhraseText}
                      placeholder="常用语内容（如 user@example.com）"
                    />
                    <PillButton
                      variant="primary"
                      disabled={!phraseCode.trim() || !phraseText.trim()}
                      onClick={async () => {
                        const next = [
                          ...(snap.customPhrases ?? []),
                          {
                            id: `p_${Date.now()}`,
                            code: phraseCode.trim().toLowerCase(),
                            text: phraseText.trim(),
                            weight: 100,
                          },
                        ];
                        await invoke("save_custom_phrases", { phrases: next });
                        setPhraseCode("");
                        setPhraseText("");
                      }}
                    >
                      添加
                    </PillButton>
                  </div>

                  {(snap.customPhrases ?? []).length === 0 ? (
                    <div className="text-[12.5px] text-[#9CA3AF] py-3 text-center">
                      暂无自定义常用语，填写上方简码与内容即可添加
                    </div>
                  ) : (
                    <div className="divide-y divide-[#F1F3F6] dark:divide-[#262A34] rounded-lg border border-[#ECEEF2] dark:border-[#2B2F3A]">
                      {(snap.customPhrases ?? []).map((p) => (
                        <div
                          key={p.id}
                          className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-[13px]"
                        >
                          <div className="min-w-0 flex-1 flex items-center gap-2.5">
                            <span className="shrink-0 px-2 py-0.5 rounded bg-[#EFF6FF] dark:bg-[#1E293B] text-[#2563EB] dark:text-[#60A5FA] font-mono text-[12px]">
                              {p.code}
                            </span>
                            <span className="truncate">{p.text}</span>
                          </div>
                          <PillButton
                            variant="danger"
                            onClick={async () => {
                              const next = (snap.customPhrases ?? []).filter(
                                (item) => item.id !== p.id
                              );
                              await invoke("save_custom_phrases", { phrases: next });
                            }}
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </PillButton>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </SettingCard>
            </>
          )}

          {/* Tab 3: 模型配置 */}
          {tab === "models" && (
            <ModelsView
              snap={snap}
              cfg={cfg}
              patchCfg={patchCfg}
              saveModelConfig={saveModelConfig}
              includeCloudKeys={includeCloudKeys}
              setIncludeCloudKeys={setIncludeCloudKeys}
            />
          )}

          {/* Tab 4: 语音与快捷键 */}
          {tab === "voice" && (
            <>
              <SettingCard title="语音识别与 AI 润色">
                <SettingRow label="语音识别模式" desc={snap.voiceStatus}>
                  <SegmentedControl
                    value={cfg.asrMode === "offline" ? "offline" : "online"}
                    onChange={(v) => saveModelConfig({ asrMode: v })}
                    options={[
                      { value: "online", label: "在线 API" },
                      { value: "offline", label: "离线端侧" },
                    ]}
                  />
                </SettingRow>
                {cfg.asrMode === "offline" ? (
                  <SettingRow label="离线语音模型">
                    <div className="flex items-center gap-2">
                      <SelectInput
                        value={cfg.offlineAsrModelId || ""}
                        onChange={(v) => saveModelConfig({ offlineAsrModelId: v })}
                        options={[
                          { value: "", label: "未选择" },
                          ...snap.offlineAsrModels
                            .filter((m) => m.installed)
                            .map((m) => ({ value: m.id, label: m.name })),
                        ]}
                      />
                      <PillButton onClick={() => setTab("models")}>
                        管理模型
                      </PillButton>
                    </div>
                  </SettingRow>
                ) : (
                  <SettingRow label="在线语音模型">
                    <div className="flex items-center gap-2">
                      {(snap.configuredModels ?? []).some((m) => m.kind === "asr") ? (
                        <SelectInput
                          value={snap.selectedAsrModelId || ""}
                          onChange={(v) =>
                            invoke("select_usage_model", { usage: "asr", modelId: v })
                          }
                          options={[
                            { value: "", label: "请选择语音模型" },
                            ...(snap.configuredModels ?? [])
                              .filter((m) => m.kind === "asr")
                              .map((m) => ({ value: m.id, label: m.name })),
                          ]}
                        />
                      ) : (
                        <PillButton variant="primary" onClick={() => setTab("models")}>
                          去添加语音模型
                        </PillButton>
                      )}
                    </div>
                  </SettingRow>
                )}
                <SettingRow label="语音识别后自动 AI 润色" desc="去除口癖停顿并补全标点">
                  <ToggleSwitch
                    checked={cfg.llmPostProcessEnabled}
                    onChange={(v) => saveModelConfig({ llmPostProcessEnabled: v })}
                  />
                </SettingRow>
                {cfg.llmPostProcessEnabled && (
                  <SettingRow label="语音润色模型">
                    <SelectInput
                      value={snap.selectedVoicePolishModelId || ""}
                      onChange={(v) =>
                        invoke("select_usage_model", {
                          usage: "voice_polish",
                          modelId: v,
                        })
                      }
                      options={[
                        { value: "", label: "跟随 AI 助手大模型" },
                        ...(snap.configuredModels ?? [])
                          .filter((m) => m.kind === "llm")
                          .map((m) => ({ value: m.id, label: m.name })),
                      ]}
                    />
                  </SettingRow>
                )}
              </SettingCard>

              <SettingCard
                title="全局快捷键"
                subtitle="点击按钮后按下组合键；Esc 取消，Backspace 关闭"
              >
                <SettingRow label="语音输入">
                  <HotkeyRecorder
                    value={cfg.voiceHotkey}
                    defaultValue="alt+v"
                    onChange={(v) => saveModelConfig({ voiceHotkey: v })}
                  />
                </SettingRow>
                <SettingRow label="AI 快捷助手">
                  <HotkeyRecorder
                    value={cfg.aiHotkey}
                    defaultValue="alt+q"
                    onChange={(v) => saveModelConfig({ aiHotkey: v })}
                  />
                </SettingRow>
                <SettingRow label="剪贴板历史">
                  <HotkeyRecorder
                    value={cfg.clipboardHotkey}
                    defaultValue="alt+c"
                    onChange={(v) => saveModelConfig({ clipboardHotkey: v })}
                  />
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="打字与标点快捷键"
                subtitle="中英文切换键、简繁切换、标点切换与翻页键"
              >
                <SettingRow label="中 / 英文切换键">
                  <SelectInput
                    value={cfg.switchKey || "shift_l"}
                    onChange={(v) => saveAppearance({ switchKey: v })}
                    options={[
                      { value: "shift_l", label: "左 Shift（默认）" },
                      { value: "shift_r", label: "右 Shift" },
                      { value: "shift_both", label: "左 / 右 Shift" },
                      { value: "control_l", label: "左 Ctrl" },
                      { value: "control_r", label: "右 Ctrl" },
                      { value: "none", label: "关闭单键切换" },
                    ]}
                  />
                </SettingRow>
                {cfg.switchKey !== "none" && (
                  <SettingRow label="打字中途切换行为" desc="输入拼音到一半按切换键时的处理方式">
                    <SelectInput
                      value={cfg.shiftMode || "commit_code"}
                      onChange={(v) => saveAppearance({ shiftMode: v })}
                      options={[
                        { value: "commit_code", label: "字母直接上屏并切换（默认）" },
                        { value: "commit_text", label: "首选汉字上屏并切换" },
                        { value: "inline_ascii", label: "行内临时输入英文" },
                      ]}
                    />
                  </SettingRow>
                )}
                <SettingRow label="简繁快速切换">
                  <SelectInput
                    value={cfg.tradToggleHotkey || "ctrl+shift+f"}
                    onChange={(v) => saveAppearance({ tradToggleHotkey: v })}
                    options={[
                      { value: "ctrl+shift+f", label: "Ctrl + Shift + F（默认）" },
                      { value: "ctrl+shift+j", label: "Ctrl + Shift + J" },
                      { value: "off", label: "关闭" },
                    ]}
                  />
                </SettingRow>
                <SettingRow label="中 / 英文标点切换">
                  <SelectInput
                    value={cfg.punctToggleHotkey || "ctrl+period"}
                    onChange={(v) => saveAppearance({ punctToggleHotkey: v })}
                    options={[
                      { value: "ctrl+period", label: "Ctrl + .（默认）" },
                      { value: "off", label: "关闭" },
                    ]}
                  />
                </SettingRow>
                <SettingRow
                  label="逗号 / 句号翻页（, / .）"
                  desc="默认已支持 - / = 与 PageUp / PageDown 翻页"
                >
                  <ToggleSwitch
                    checked={!!cfg.pageCommaPeriod}
                    onChange={(v) => saveAppearance({ pageCommaPeriod: v })}
                  />
                </SettingRow>
              </CollapsibleSection>
            </>
          )}

          {/* Tab 4: AI 助手 */}
          {tab === "ai" && (
            <>
              <SettingCard
                title="AI 文本助手"
                subtitle={snap.aiStatus && snap.aiStatus !== "就绪" ? snap.aiStatus : undefined}
                action={
                  <div className="flex items-center gap-2">
                    {(snap.configuredModels ?? []).some((m) => m.kind === "llm") ? (
                      <SelectInput
                        value={snap.selectedLlmModelId || ""}
                        onChange={(v) =>
                          invoke("select_usage_model", { usage: "llm", modelId: v })
                        }
                        options={[
                          { value: "", label: "请选择大模型" },
                          ...(snap.configuredModels ?? [])
                            .filter((m) => m.kind === "llm")
                            .map((m) => ({ value: m.id, label: m.name })),
                        ]}
                      />
                    ) : (
                      <PillButton variant="primary" onClick={() => setTab("models")}>
                        去添加大模型
                      </PillButton>
                    )}
                    <SegmentedControl
                      value={aiStyle}
                      onChange={setAiStyle}
                      options={[
                        { value: "auto", label: "自动" },
                        { value: "work", label: "工作正式" },
                        { value: "casual", label: "日常聊天" },
                      ]}
                    />
                  </div>
                }
              >
                <div className="p-5 space-y-3.5">
                  <div className="flex flex-wrap gap-1.5">
                    {(snap.aiActions?.length ? snap.aiActions : AI_ACTIONS).map((a) => (
                      <PillButton
                        key={a.id}
                        disabled={snap.aiBusy}
                        onClick={() =>
                          invoke("run_ai_action", {
                            actionId: a.id,
                            inputText: aiInput,
                            styleBucket: aiStyle,
                          }).catch((err) =>
                            showToast(
                              err instanceof Error
                                ? err.message
                                : String(err || "执行 AI 动作失败")
                            )
                          )
                        }
                      >
                        {a.label}
                      </PillButton>
                    ))}
                  </div>
                  <div className="grid grid-cols-2 gap-3">
                    <textarea
                      rows={9}
                      value={aiInput}
                      onChange={(e) => setAiInput(e.target.value)}
                      placeholder="输入或按 Alt+Q 自动带入选中文本…"
                      className="w-full rounded-xl p-3 text-[13px] bg-[#F5F6F8] dark:bg-[#242832] border border-[#E5E7EB] dark:border-[#343946] focus:outline-none focus:border-[#2563EB] resize-none"
                    />
                    <textarea
                      rows={9}
                      readOnly
                      value={aiOutput}
                      placeholder="AI 生成结果将实时流式显示在这里…"
                      className="w-full rounded-xl p-3 text-[13px] bg-[#F8FAFC] dark:bg-[#191C23] border border-[#E5E7EB] dark:border-[#343946] focus:outline-none resize-none"
                    />
                  </div>
                  <div className="flex items-center justify-between">
                    <div>
                      {(aiInput || aiOutput) && (
                        <PillButton
                          variant="ghost"
                          onClick={() => {
                            setAiInput("");
                            setAiOutput("");
                            invoke("clear_ai_pane");
                          }}
                        >
                          清空
                        </PillButton>
                      )}
                    </div>
                    <div className="flex gap-2">
                      {snap.aiBusy && (
                        <PillButton
                          variant="danger"
                          onClick={() => invoke("stop_ai_stream")}
                        >
                          停止生成
                        </PillButton>
                      )}
                      <PillButton
                        disabled={!aiOutput.trim()}
                        onClick={() => invoke("copy_ai_output", { text: aiOutput })}
                      >
                        <Copy className="w-3.5 h-3.5" /> 复制结果
                      </PillButton>
                      <PillButton
                        variant="primary"
                        disabled={!aiOutput.trim()}
                        onClick={() => invoke("paste_ai_output", { text: aiOutput })}
                      >
                        <Send className="w-3.5 h-3.5" /> 贴回原窗口
                      </PillButton>
                    </div>
                  </div>
                </div>
              </SettingCard>

              <CollapsibleSection
                title="个人风格画像"
                subtitle="自定义工作与日常场景的语气偏好"
              >
                <div className="p-5 space-y-3">
                  <TextInput
                    value={cfg.styleProfileWork}
                    onChange={(v) => patchCfg({ styleProfileWork: v })}
                    placeholder="工作场景风格（如：简洁专业、分条列点）"
                  />
                  <TextInput
                    value={cfg.styleProfileCasual}
                    onChange={(v) => patchCfg({ styleProfileCasual: v })}
                    placeholder="日常聊天风格（如：自然轻松、简短口语）"
                  />
                  <PillButton
                    variant="primary"
                    onClick={() => {
                      const saveSeq = dirtyEditSeqRef.current;
                      invoke("save_style_profiles", {
                        work: cfg.styleProfileWork,
                        casual: cfg.styleProfileCasual,
                      })
                        .then(() =>
                          clearDirtyKeys(["styleProfileWork", "styleProfileCasual"], saveSeq)
                        )
                        .catch((err) =>
                          showToast(
                            err instanceof Error
                              ? err.message
                              : String(err || "保存风格画像失败")
                          )
                        );
                    }}
                  >
                    保存风格画像
                  </PillButton>
                </div>
              </CollapsibleSection>
            </>
          )}

          {/* Tab 6: 同步与互传 */}
          {tab === "sync" && (
            <>
              <div className="flex items-center justify-between gap-3 flex-wrap">
                <SegmentedControl
                  value={syncSubTab}
                  onChange={setSyncSubTab}
                  options={[
                    { value: "sync", label: "云端同步" },
                    { value: "transfer", label: "文件互传" },
                  ]}
                />
              </div>

              {syncSubTab === "sync" ? (
                <>
                  <SettingCard
                    title="统一同步服务器"
                    subtitle={`剪贴板：${snap.scStatus} · 词库：${snap.rimeStatus}`}
                    action={
                      <div className="flex gap-2">
                        <PillButton onClick={() => invoke("test_server")}>
                          测试连通
                        </PillButton>
                        <PillButton variant="primary" onClick={saveSyncConfig}>
                          保存配置
                        </PillButton>
                      </div>
                    }
                  >
                    <div className="p-5 space-y-3">
                      <TextInput
                        value={cfg.serverPrimaryUrl}
                        onChange={(v) => patchCfg({ serverPrimaryUrl: v })}
                        placeholder="统一后端主地址（如 https://sync.example.com）"
                      />
                      <div className="grid grid-cols-2 gap-3">
                        <TextInput
                          value={cfg.serverUsername}
                          onChange={(v) => patchCfg({ serverUsername: v })}
                          placeholder="用户名"
                        />
                        <TextInput
                          type="password"
                          value={cfg.serverPassword}
                          onChange={(v) => patchCfg({ serverPassword: v })}
                          placeholder="密码（留空保持不变）"
                        />
                      </div>
                    </div>
                    <SettingRow label="启用剪贴板自动同步">
                      <div className="flex items-center gap-2.5">
                        {cfg.scEnabled && (
                          <PillButton onClick={() => invoke("pull_clipboard_now")}>
                            立即拉取
                          </PillButton>
                        )}
                        <ToggleSwitch
                          checked={cfg.scEnabled}
                          onChange={(v) => patchCfg({ scEnabled: v })}
                        />
                      </div>
                    </SettingRow>
                    <SettingRow label="启用词库定时同步">
                      <div className="flex items-center gap-2.5">
                        {cfg.rimeEnabled && (
                          <PillButton onClick={() => invoke("sync_rime_now")}>
                            立即同步
                          </PillButton>
                        )}
                        <ToggleSwitch
                          checked={cfg.rimeEnabled}
                          onChange={(v) => patchCfg({ rimeEnabled: v })}
                        />
                      </div>
                    </SettingRow>
                    {cfg.rimeEnabled && (
                      <SettingRow label="词库同步间隔（分钟）">
                        <SelectInput
                          value={String(cfg.rimeSyncIntervalMin)}
                          onChange={(v) =>
                            patchCfg({ rimeSyncIntervalMin: Number(v) })
                          }
                          options={[10, 15, 30, 60, 120].map((m) => ({
                            value: String(m),
                            label: `每 ${m} 分钟`,
                          }))}
                        />
                      </SettingRow>
                    )}
                    {(cfg.scEnabled || cfg.rimeEnabled || snap.paused) && (
                      <SettingRow label="暂停自动同步" desc="临时暂停后台定时同步">
                        <ToggleSwitch
                          checked={snap.paused}
                          onChange={() => invoke("toggle_pause")}
                        />
                      </SettingRow>
                    )}
                  </SettingCard>

                  <CollapsibleSection
                    title="高级同步设置"
                    subtitle="备用地址、设备标识与接收目录"
                  >
                    <SettingRow label="统一后端备用地址">
                      <TextInput
                        className="w-64"
                        value={cfg.serverBackupUrl}
                        onChange={(v) => patchCfg({ serverBackupUrl: v })}
                        placeholder="可选，主地址不可达时自动切换"
                      />
                    </SettingRow>
                    <SettingRow label="本机显示名称">
                      <TextInput
                        className="w-48"
                        value={cfg.displayName}
                        onChange={(v) => patchCfg({ displayName: v })}
                      />
                    </SettingRow>
                    <SettingRow label="设备 ID">
                      <TextInput
                        className="w-48"
                        value={cfg.deviceId}
                        onChange={(v) => patchCfg({ deviceId: v })}
                      />
                    </SettingRow>
                    <SettingRow label="文件接收目录">
                      <TextInput
                        className="w-64"
                        value={cfg.downloadsDir}
                        onChange={(v) => patchCfg({ downloadsDir: v })}
                      />
                    </SettingRow>
                  </CollapsibleSection>
                </>
              ) : (
                <SettingCard
                  title="文件传输助手"
                  subtitle="优先局域网 / 组网直连，无法直连时自动走实时中转"
                  action={
                    <PillButton
                      variant="primary"
                      onClick={() => invoke("open_transfer_window")}
                    >
                      <Send className="w-3.5 h-3.5" /> 打开文件传输助手
                    </PillButton>
                  }
                >
                  <SettingRow
                    label="直连传输状态"
                    desc={
                      snap.directReady
                        ? `已就绪 · 发现 ${snap.nodes.filter((n) => n.nodeId !== "__shared__").length} 台设备`
                        : "正在启动直连服务…"
                    }
                  >
                    <StatusBadge
                      ok={Boolean(snap.directReady)}
                      label={snap.directReady ? "已就绪" : "启动中"}
                    />
                  </SettingRow>
                  <SettingRow
                    label="资源管理器右键菜单"
                    desc="右键任意文件时显示「使用回响输入法传输」入口"
                  >
                    <ToggleSwitch
                      checked={Boolean(cfg.explorerContextMenuEnabled)}
                      onChange={async (v) => {
                        patchCfg({ explorerContextMenuEnabled: v });
                        const saveSeq = dirtyEditSeqRef.current;
                        try {
                          await invoke("set_explorer_context_menu", { enabled: v });
                          clearDirtyKeys(["explorerContextMenuEnabled"], saveSeq);
                        } catch (err) {
                          patchCfg({ explorerContextMenuEnabled: !v });
                          clearDirtyKeys(["explorerContextMenuEnabled"], dirtyEditSeqRef.current);
                          showToast(err instanceof Error ? err.message : String(err || "更新右键菜单失败"));
                        }
                      }}
                    />
                  </SettingRow>
                </SettingCard>
              )}
            </>
          )}

          {/* Tab 7: 关于与更新 */}
          {tab === "about" && (
            <>
              <SettingCard
                title={`EchoIME v${snap.appVersion}`}
                subtitle={`${snap.updateStatus} · 上次检查：${fmtRelativeTime(cfg.lastUpdateCheckMs)}${
                  !snap.availableUpdate && cfg.skippedUpdateVersion
                    ? ` · 已跳过 v${cfg.skippedUpdateVersion}`
                    : ""
                }`}
                action={
                  !snap.availableUpdate && !snap.updateDownload ? (
                    <PillButton
                      variant="primary"
                      onClick={() => invoke("check_update_now")}
                    >
                      <RefreshCw className="w-3.5 h-3.5" /> 检查更新
                    </PillButton>
                  ) : undefined
                }
              >
                {snap.availableUpdate && (
                  <div className="p-5 bg-[#F8FAFF] dark:bg-[#192234] space-y-3">
                    <div className="flex items-center justify-between gap-3">
                      <div className="min-w-0 flex-1">
                        <div className="text-[14px] font-semibold text-[#2563EB] dark:text-[#60A5FA]">
                          发现新版本 v{snap.appVersion} → v{snap.availableUpdate.version}
                        </div>
                        <div className="text-[12px] text-[#6B7280] mt-0.5">
                          安装包大小：{fmtBytes(snap.availableUpdate.size)}
                          {snap.availableUpdate.publishedAt
                            ? ` · 发布于 ${fmtDate(snap.availableUpdate.publishedAt)}`
                            : ""}
                        </div>
                      </div>
                      {!snap.updateDownload && (
                        <div className="flex items-center gap-3 shrink-0">
                          <button
                            type="button"
                            onClick={() => invoke("skip_update")}
                            className="text-[12px] text-[#6B7280] hover:text-[#111827] dark:hover:text-[#F3F4F6] cursor-pointer"
                          >
                            跳过此版
                          </button>
                          <PillButton
                            variant="primary"
                            onClick={() => invoke("download_and_install_update")}
                          >
                            <Download className="w-3.5 h-3.5" /> 下载并安装
                          </PillButton>
                        </div>
                      )}
                    </div>
                    {snap.availableUpdate.notes && (
                      <pre className="text-[12px] whitespace-pre-wrap text-[#4B5563] dark:text-[#D1D5DB] bg-white/70 dark:bg-black/20 rounded-lg p-3">
                        {snap.availableUpdate.notes}
                      </pre>
                    )}
                    {snap.updateDownload && (
                      <div className="space-y-1.5">
                        <div className="flex items-center justify-between gap-2 text-[12px] text-[#2563EB] dark:text-[#93C5FD]">
                          <span>
                            {snap.updateDownload.stage}（
                            {Math.round(snap.updateDownload.ratio * 100)}%）
                          </span>
                          <div className="flex items-center gap-3">
                            <span>
                              {fmtBytes(snap.updateDownload.downloadedBytes)} /{" "}
                              {fmtBytes(snap.updateDownload.totalBytes)}
                            </span>
                            <PillButton
                              variant="danger"
                              className="h-7 px-2.5 text-[12px]"
                              onClick={() => invoke("cancel_update_download")}
                            >
                              取消下载
                            </PillButton>
                          </div>
                        </div>
                        <div className="h-1.5 rounded-full bg-white dark:bg-black/30 overflow-hidden">
                          <div
                            className="h-full bg-[#2563EB] transition-all"
                            style={{
                              width: `${Math.round(snap.updateDownload.ratio * 100)}%`,
                            }}
                          />
                        </div>
                      </div>
                    )}
                  </div>
                )}
                <SettingRow
                  label="系统默认输入法"
                  desc={
                    snap.isDefaultIme
                      ? "已设为 Windows 持久默认，重启电脑后保持为 EchoIME"
                      : "写入 Windows 替代默认输入法，防止重启后回切其他输入法"
                  }
                >
                  <div className="flex items-center gap-2">
                    <PillButton
                      variant={snap.isDefaultIme ? "secondary" : "primary"}
                      onClick={() => invoke("set_default_ime")}
                    >
                      {snap.isDefaultIme ? "重新设为默认" : "设为系统默认"}
                    </PillButton>
                    <PillButton onClick={() => invoke("open_win_keyboard")}>
                      <ExternalLink className="w-3.5 h-3.5" /> 键盘设置
                    </PillButton>
                  </div>
                </SettingRow>
                <SettingRow
                  label="自动更新"
                  desc="后台自动检测，空闲时静默升级"
                >
                  <ToggleSwitch
                    checked={cfg.autoUpdate}
                    onChange={(v) => saveUpdatePrefs({ autoUpdate: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="开源许可与引擎"
                  desc="GPL-3.0-or-later · 内置纯 Rust WowType 引擎 + 雾凇词库"
                >
                  <span className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF]">
                    v{snap.appVersion}
                  </span>
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="高级与排障"
                subtitle="自定义更新源、本地数据目录与运行日志"
              >
                <SettingRow label="自定义更新清单 URL" desc="留空默认使用 GitHub Releases">
                  <div className="flex items-center gap-2">
                    <TextInput
                      className="w-64"
                      value={cfg.updateManifestUrl}
                      onChange={(v) => patchCfg({ updateManifestUrl: v })}
                      placeholder="https://example.com/update-manifest.json"
                    />
                    <PillButton variant="primary" onClick={() => saveUpdatePrefs()}>
                      保存
                    </PillButton>
                  </div>
                </SettingRow>
                <SettingRow label="本地数据目录" desc="查看词库与配置文件所在文件夹">
                  <PillButton onClick={() => invoke("open_data_dir")}>
                    <FolderOpen className="w-3.5 h-3.5" /> 打开目录
                  </PillButton>
                </SettingRow>
                <div className="p-4">
                  <div className="text-[12px] font-medium text-[#6B7280] dark:text-[#9CA3AF] mb-2">
                    运行日志
                  </div>
                  <pre className="text-[11.5px] leading-relaxed text-[#4B5563] dark:text-[#9CA3AF] max-h-56 overflow-y-auto whitespace-pre-wrap font-mono">
                    {snap.logsText || "暂无日志"}
                  </pre>
                </div>
              </CollapsibleSection>
            </>
          )}
        </div>
      </main>
    </div>
  );
}
