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
  Pause,
  Play,
  ExternalLink,
} from "lucide-react";
import { ModelsView } from "./components/ModelsView";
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
  { id: "polish", label: "润色" },
  { id: "fix", label: "纠错" },
  { id: "concise", label: "精简" },
  { id: "expand", label: "扩写" },
  { id: "translate_en", label: "译英文" },
  { id: "translate_zh", label: "译中文" },
  { id: "formal", label: "正式语气" },
  { id: "casual", label: "轻松口语" },
  { id: "summarize", label: "提炼要点" },
];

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
    <div className="rounded-xl bg-[#EEF2F7] dark:bg-[#111318] p-5 flex items-center justify-center border border-[#E5E7EB] dark:border-[#262A34]">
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
  const [toast, setToast] = useState<{ id: number; text: string } | null>(null);
  const toastIdRef = useRef(0);
  const [phraseCode, setPhraseCode] = useState("");
  const [phraseText, setPhraseText] = useState("");
  const [phraseWeight, setPhraseWeight] = useState("100");
  const [aiInput, setAiInput] = useState("");
  const [aiOutput, setAiOutput] = useState("");
  const [aiStyle, setAiStyle] = useState("auto");
  const [selectedNode, setSelectedNode] = useState("__shared__");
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
        setCfg((prev) => prev ?? next.config);
        if (next.aiOutputText) setAiOutput(next.aiOutputText);
      } else if (ev.type === "toast") {
        showToast(String(ev.payload ?? ""));
      } else if (ev.type === "navigate") {
        const p = ev.payload as { tab?: TabId; subTab?: "sync" | "transfer"; refreshAi?: boolean };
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

  const patchCfg = (patch: Partial<DesktopConfig>) => {
    setCfg((prev) => (prev ? { ...prev, ...patch } : prev));
  };

  const saveAppearance = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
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
  };

  const saveInputSettings = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    setCfg(merged);
    await invoke("save_input_settings", {
      inputSchema: merged.inputSchema,
      enableCorrection: merged.enableCorrection,
      imeEmojiEnabled: merged.imeEmojiEnabled,
      imeAutoSpaceCnEn: merged.imeAutoSpaceCnEn,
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
  };

  const saveModelConfig = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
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
  };

  const saveSyncConfig = async () => {
    if (!cfg) return;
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
  };

  const saveUpdatePrefs = async (override?: Partial<DesktopConfig>) => {
    if (!cfg) return;
    const merged = { ...cfg, ...(override ?? {}) };
    setCfg(merged);
    await invoke("save_update_config", {
      autoUpdate: merged.autoUpdate,
      updateManifestUrl: merged.updateManifestUrl,
    });
  };

  if (!snap || !cfg) {
    return (
      <div className="h-full flex items-center justify-center bg-[#F5F6F8] dark:bg-[#14161B] text-[#6B7280] text-sm">
        正在加载 EchoIME…
      </div>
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
                    label={snap.builtinImeReady ? "内置雾凇词库已就绪" : "词库引擎初始化中"}
                  />
                </div>
                <div className="rounded-lg bg-[#F8FAFC] dark:bg-[#242832] p-3.5 text-[12.5px] text-[#4B5563] dark:text-[#D1D5DB] space-y-1.5 leading-relaxed">
                  <div>1. 按 <kbd className="px-1.5 py-0.5 rounded bg-white dark:bg-[#1E2128] border border-[#E5E7EB] dark:border-[#343946] text-[11.5px]">Win + Space</kbd> 切换到「EchoIME 输入法」。</div>
                  <div>2. 任务栏右下角会显示钴蓝「中」或石板灰「英」图标：左键切中英，右键打开全部菜单。</div>
                  <div>3. 右键候选词可直接删除误学错词；已默认开启智能拼写纠错与按应用记住中英文状态。</div>
                </div>
                <div className="flex gap-2">
                  <PillButton
                    variant="primary"
                    onClick={() => invoke("refresh_status")}
                  >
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
              {(() => {
                const hans = snap.grammarModels.find((m) => m.id === "rime_wanxiang_lts_zh_hans");
                if (!hans) return null;
                const dl = snap.modelDownload;
                return (
                  <SettingCard
                    title="推荐增强：万象简体语法模型"
                    subtitle="显著提升长句首选准确度（约 364 MB，下载后自动启用）"
                  >
                    <SettingRow
                      label={hans.name}
                      desc={
                        dl
                          ? `${dl.stage} (${Math.round((dl.downloadedBytes / Math.max(dl.totalBytes, 1)) * 100)}%)`
                          : hans.active
                            ? "已启用，长句语境重排生效中"
                            : hans.installed
                              ? "已下载，点击即可启用"
                              : "未安装 · 已默认开启智能拼写纠错"
                      }
                    >
                      {dl ? (
                        <PillButton onClick={() => invoke("cancel_model_download")}>
                          取消下载
                        </PillButton>
                      ) : hans.active ? (
                        <StatusBadge ok label="已启用" />
                      ) : hans.installed ? (
                        <PillButton
                          variant="primary"
                          onClick={() => invoke("activate_model", { id: hans.id })}
                        >
                          立即启用
                        </PillButton>
                      ) : (
                        <PillButton
                          variant="primary"
                          onClick={() => invoke("download_model", { id: hans.id })}
                        >
                          一键下载并启用
                        </PillButton>
                      )}
                    </SettingRow>
                  </SettingCard>
                );
              })()}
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
                    Rime 词库同步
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
    { id: "input", label: "输入与常用语", icon: Sparkles },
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

        <div className="pt-3 border-t border-[#F1F3F6] dark:border-[#262A34]">
          <PillButton
            className="w-full"
            onClick={() => invoke("toggle_pause")}
          >
            {snap.paused ? (
              <>
                <Play className="w-3.5 h-3.5" /> 恢复自动同步
              </>
            ) : (
              <>
                <Pause className="w-3.5 h-3.5" /> 暂停自动同步
              </>
            )}
          </PillButton>
        </div>
      </aside>

      {/* 右侧主内容区 */}
      <main className="flex-1 flex flex-col min-w-0 overflow-hidden">
        {/* 顶部全局更新提示横幅（平时自动隐藏） */}
        {snap.availableUpdate && (
          <div className="px-6 py-2.5 bg-[#EFF6FF] dark:bg-[#1B2538] border-b border-[#DBEAFE] dark:border-[#263552] flex items-center justify-between gap-3">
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
                disabled={!!snap.updateDownload}
                onClick={() => {
                  setTab("about");
                  if (!snap.updateDownload) {
                    invoke("download_and_install_update");
                  }
                }}
              >
                {snap.updateDownload
                  ? `下载中 ${Math.round(snap.updateDownload.ratio * 100)}%`
                  : "立即升级"}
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
              <div className="flex items-center justify-between flex-wrap gap-3">
                <div className="flex items-center gap-2 flex-wrap">
                  <StatusBadge
                    ok={snap.builtinImeReady}
                    label={snap.builtinImeReady ? "内置引擎就绪" : "伴侣模式"}
                  />
                  <StatusBadge
                    ok={snap.tsfRegistered}
                    label={snap.tsfRegistered ? "系统输入法已注册" : "未注册 TSF"}
                  />
                  <StatusBadge
                    ok={snap.scHealthy}
                    label={snap.scHealthy ? "剪贴板已连通" : "剪贴板待连接"}
                  />
                  <StatusBadge
                    ok={snap.webdavHealthy}
                    label={snap.webdavHealthy ? "词库已连通" : "词库待连接"}
                  />
                </div>
                <div className="flex items-center gap-2">
                  <PillButton
                    variant={snap.voiceRecording ? "danger" : "primary"}
                    onClick={() => invoke("toggle_voice")}
                  >
                    <Mic className="w-3.5 h-3.5" />
                    {snap.voiceRecording ? "停止录音" : "语音输入"}
                  </PillButton>
                  <PillButton onClick={() => invoke("sync_rime_now")}>
                    <RefreshCw className="w-3.5 h-3.5" /> 同步词库
                  </PillButton>
                </div>
              </div>

              <CandidatePreview
                themeId={cfg.imeThemeId}
                darkMode={darkMode}
                horizontal={cfg.imeHorizontal}
                fontSize={cfg.imeFontSize}
                pageSize={cfg.pageSize}
              />

              <SettingCard title="外观样式">
                <SettingRow label="主题风格" desc="自动适配系统深浅色或固定为钴蓝 / 微信配色">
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
                <SettingRow label="候选词排布" desc="横排更贴近现代习惯，竖排适合长词对比">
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
              </SettingCard>

              <SettingCard title="浮窗与交互">
                <SettingRow
                  label="显示悬浮迷你状态栏"
                  desc="可拖拽到屏幕任意位置，悬停显示按钮提示"
                >
                  <ToggleSwitch
                    checked={cfg.imeShowFloatingBar}
                    onChange={(v) => saveAppearance({ imeShowFloatingBar: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="切换中英时显示光标旁胶囊"
                  desc="按 Shift 切换中英文时在光标旁轻提示后淡出"
                >
                  <ToggleSwitch
                    checked={cfg.imeShowModePill}
                    onChange={(v) => saveAppearance({ imeShowModePill: v })}
                  />
                </SettingRow>
                <SettingRow label="左 Shift 切换行为">
                  <SelectInput
                    value={cfg.shiftMode}
                    onChange={(v) => saveAppearance({ shiftMode: v })}
                    options={[
                      { value: "commit_code", label: "上屏已输编码并切英文" },
                      { value: "commit_text", label: "上屏首选中文并切英文" },
                      { value: "clear", label: "清空编码并切英文" },
                      { value: "inline_ascii", label: "仅切换中英文" },
                    ]}
                  />
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="高级外观与目录"
                subtitle="字体名称、圆角细节与本地 Rime 词库目录"
              >
                <SettingRow label="候选字体名称">
                  <TextInput
                    className="w-48"
                    value={cfg.fontFace}
                    onChange={(v) => patchCfg({ fontFace: v })}
                  />
                </SettingRow>
                <SettingRow label="Rime 词库目录" desc={snap.rimeEnvSummary}>
                  <div className="flex gap-2">
                    <PillButton onClick={() => invoke("open_rime_dir")}>
                      <FolderOpen className="w-3.5 h-3.5" /> 打开目录
                    </PillButton>
                    <PillButton variant="primary" onClick={() => saveAppearance()}>
                      保存高级外观
                    </PillButton>
                  </div>
                </SettingRow>
              </CollapsibleSection>
            </>
          )}

          {/* Tab 2: 输入与常用语（参考微信输入法） */}
          {tab === "input" && (
            <>
              <SettingCard
                title="输入方案与智能辅助"
                subtitle="支持全拼与主流双拼方案，修改方案后趁空闲自动静默生效"
              >
                <SettingRow label="拼音输入方案" desc="切换全拼或双拼方案（雾凇拼音词库）">
                  <SelectInput
                    value={cfg.inputSchema || "rime_ice"}
                    onChange={(v) => saveInputSettings({ inputSchema: v })}
                    options={[
                      { value: "rime_ice", label: "雾凇全拼（默认）" },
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
                  label="Emoji 表情联想候选"
                  desc="打「哈哈」「加油」等词汇时在候选中提示对应 Emoji"
                >
                  <ToggleSwitch
                    checked={cfg.imeEmojiEnabled}
                    onChange={(v) => saveInputSettings({ imeEmojiEnabled: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="中英文之间自动加空格"
                  desc="连续输入中文与英文/数字时自动补一个半角空格"
                >
                  <ToggleSwitch
                    checked={cfg.imeAutoSpaceCnEn}
                    onChange={(v) => saveInputSettings({ imeAutoSpaceCnEn: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="单机纯离线隐私模式"
                  desc="开启后暂停云同步与后台联网检查，仅保留本地打字与离线语音"
                >
                  <ToggleSwitch
                    checked={cfg.offlinePrivacyMode}
                    onChange={(v) => saveInputSettings({ offlinePrivacyMode: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="智能拼写纠错"
                  desc="自动纠正全拼/双拼中的相邻误触键与字母错序（开启后静默生效）"
                >
                  <ToggleSwitch
                    checked={cfg.enableCorrection !== false}
                    onChange={(v) => saveInputSettings({ enableCorrection: v })}
                  />
                </SettingRow>
                <SettingRow
                  label="按应用记住中英文状态"
                  desc="终端与代码编辑器首次默认英文，手动切换后按程序自动记忆"
                >
                  <ToggleSwitch
                    checked={cfg.imeRememberAppMode !== false}
                    onChange={(v) => saveInputSettings({ imeRememberAppMode: v })}
                  />
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="模糊音设置"
                subtitle="勾选易混淆的声母/韵母对，开启后自动写入雾凇拼音规则"
              >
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
                subtitle="为邮箱、地址、常用回复设置简码，打简码直接置顶出候选（全拼与双拼通用）"
              >
                <div className="p-5 space-y-3">
                  <div className="grid grid-cols-[120px_1fr_84px_auto] gap-2 items-center">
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
                    <TextInput
                      value={phraseWeight}
                      onChange={setPhraseWeight}
                      placeholder="权重 100"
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
                            weight: Math.max(1, Number(phraseWeight) || 100),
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

          {/* Tab 3: 语音与快捷键 */}
          {tab === "voice" && (
            <>
              <SettingCard
                title="全局快捷键"
                subtitle="点击按钮后直接按下想要的组合键；按 Esc 取消，按 Backspace 关闭"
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

              <SettingCard
                title="打字快捷键"
                subtitle="参考微信输入法常用按键习惯，修改后空闲时自动静默生效"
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
                  <SettingRow label="打字中途切换行为" desc="输入拼音到一半按切换键时如何处理已输入的字母">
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
                      { value: "ctrl+shift+f", label: "Ctrl + Shift + F（微信默认）" },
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
                <SettingRow
                  label="内置常用按键"
                  desc="Ctrl + ` 或 F4 打开输入法选单 · [ / ] 以词定字"
                >
                  <span className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF] whitespace-nowrap">
                    默认启用
                  </span>
                </SettingRow>
              </SettingCard>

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
                  <SettingRow label="离线语音模型" desc="从已下载的端侧语音模型中选择">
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
                  <SettingRow label="在线语音模型" desc="从「模型配置」中已添加的语音模型中选择">
                    <div className="flex items-center gap-2">
                      {(snap.configuredModels ?? []).some((m) => m.kind === "asr") ? (
                        <>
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
                          <PillButton onClick={() => invoke("test_asr")}>测语音</PillButton>
                        </>
                      ) : (
                        <PillButton variant="primary" onClick={() => setTab("models")}>
                          去添加语音模型
                        </PillButton>
                      )}
                    </div>
                  </SettingRow>
                )}
                <SettingRow label="语音识别后自动 AI 润色" desc="去除口癖停顿并自动补全标点">
                  <ToggleSwitch
                    checked={cfg.llmPostProcessEnabled}
                    onChange={(v) => saveModelConfig({ llmPostProcessEnabled: v })}
                  />
                </SettingRow>
                {cfg.llmPostProcessEnabled && (
                  <SettingRow label="语音润色模型" desc="可单独指定轻量快模型，或跟随 AI 助手大模型">
                    <div className="flex items-center gap-2">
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
                    </div>
                  </SettingRow>
                )}
              </SettingCard>
            </>
          )}

          {/* Tab 4: AI 助手 */}
          {tab === "ai" && (
            <>
              <SettingCard
                title="AI 文本助手"
                subtitle={snap.aiStatus}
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
                    {AI_ACTIONS.map((a) => (
                      <PillButton
                        key={a.id}
                        disabled={snap.aiBusy}
                        onClick={() =>
                          invoke("run_ai_action", {
                            actionId: a.id,
                            inputText: aiInput,
                            styleBucket: aiStyle,
                          })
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
                        onClick={() => invoke("copy_ai_output", { text: aiOutput })}
                      >
                        <Copy className="w-3.5 h-3.5" /> 复制结果
                      </PillButton>
                      <PillButton
                        variant="primary"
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
                    onClick={() =>
                      invoke("save_style_profiles", {
                        work: cfg.styleProfileWork,
                        casual: cfg.styleProfileCasual,
                      })
                    }
                  >
                    保存风格画像
                  </PillButton>
                </div>
              </CollapsibleSection>
            </>
          )}

          {/* Tab 4: 同步与互传 */}
          {tab === "sync" && (
            <>
              <div className="flex items-center justify-between gap-3 flex-wrap">
                <SegmentedControl
                  value={syncSubTab}
                  onChange={setSyncSubTab}
                  options={[
                    { value: "sync", label: "云端同步设置" },
                    { value: "transfer", label: "跨设备文件互传" },
                  ]}
                />
                <div className="shrink-0 flex items-center gap-2">
                  <PillButton onClick={() => invoke("pull_clipboard_now")}>
                    立即拉取剪贴板
                  </PillButton>
                  <PillButton onClick={() => invoke("sync_rime_now")}>
                    立即同步词库
                  </PillButton>
                </div>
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
                      <ToggleSwitch
                        checked={cfg.scEnabled}
                        onChange={(v) => patchCfg({ scEnabled: v })}
                      />
                    </SettingRow>
                    <SettingRow label="启用 Rime 词库定时同步">
                      <ToggleSwitch
                        checked={cfg.rimeEnabled}
                        onChange={(v) => patchCfg({ rimeEnabled: v })}
                      />
                    </SettingRow>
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
                  </SettingCard>

                  <CollapsibleSection
                    title="高级同步设置"
                    subtitle="备用地址、设备标识与分别指定剪贴板/WebDAV 端点"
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
                    <SettingRow label="Rime 设备 ID">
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
                  title="跨设备文件互传"
                  subtitle={snap.selfInfo}
                  action={
                    <div className="flex gap-2">
                      <PillButton onClick={() => invoke("refresh_inbox")}>
                        <RefreshCw className="w-3.5 h-3.5" /> 刷新
                      </PillButton>
                      <PillButton onClick={() => invoke("open_downloads")}>
                        <FolderOpen className="w-3.5 h-3.5" /> 接收目录
                      </PillButton>
                    </div>
                  }
                >
                  <SettingRow label="发送目标设备">
                    <div className="flex gap-2">
                      <SelectInput
                        value={selectedNode}
                        onChange={setSelectedNode}
                        options={
                          snap.nodes.length > 0
                            ? snap.nodes.map((n) => ({
                                value: n.nodeId,
                                label: n.label,
                              }))
                            : [{ value: "__shared__", label: "公共中转目录" }]
                        }
                      />
                      <PillButton
                        variant="primary"
                        onClick={() =>
                          invoke("pick_and_send_files", { targetNode: selectedNode })
                        }
                      >
                        <Send className="w-3.5 h-3.5" /> 选择文件发送
                      </PillButton>
                    </div>
                  </SettingRow>
                  {snap.queuedFiles.length > 0 && (
                    <SettingRow
                      label={`待发送队列（${snap.queuedFiles.length} 个）`}
                      desc={snap.queuedFiles.join("，")}
                    >
                      <PillButton
                        variant="primary"
                        onClick={() =>
                          invoke("send_queued_files", { targetNode: selectedNode })
                        }
                      >
                        立即发送
                      </PillButton>
                    </SettingRow>
                  )}
                  <div className="p-5 space-y-2">
                    <div className="text-[12.5px] font-medium text-[#6B7280]">
                      收件箱（{snap.incomingFiles.length}）
                    </div>
                    {snap.incomingFiles.length === 0 ? (
                      <div className="text-[12.5px] text-[#9CA3AF] py-4 text-center">
                        暂无待接收文件
                      </div>
                    ) : (
                      snap.incomingFiles.map((f) => (
                        <div
                          key={f.remotePath}
                          className="flex items-center justify-between gap-3 px-3.5 py-2.5 rounded-lg bg-[#F8FAFC] dark:bg-[#242832]"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="text-[13px] font-medium truncate">
                              {f.name}
                            </div>
                            <div className="text-[11.5px] text-[#6B7280]">
                              {f.bucketLabel} · {f.sizeText}
                            </div>
                          </div>
                          <div className="flex gap-2 shrink-0">
                            <PillButton
                              variant="primary"
                              onClick={() =>
                                invoke("download_incoming", {
                                  remotePath: f.remotePath,
                                })
                              }
                            >
                              <Download className="w-3.5 h-3.5" /> 下载
                            </PillButton>
                            <PillButton
                              variant="danger"
                              onClick={() =>
                                invoke("delete_incoming", {
                                  remotePath: f.remotePath,
                                })
                              }
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </PillButton>
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                </SettingCard>
              )}
            </>
          )}

          {/* Tab 5: 关于与更新 */}
          {tab === "about" && (
            <>
              <SettingCard
                title={`EchoIME 输入法 v${snap.appVersion}`}
                subtitle={`${snap.updateStatus} · 上次检查：${fmtRelativeTime(cfg.lastUpdateCheckMs)}${
                  !snap.availableUpdate && cfg.skippedUpdateVersion
                    ? ` · 已跳过 v${cfg.skippedUpdateVersion}`
                    : ""
                }`}
                action={
                  <PillButton
                    variant="primary"
                    disabled={!!snap.updateDownload}
                    onClick={() => invoke("check_update_now")}
                  >
                    <RefreshCw className="w-3.5 h-3.5" /> 检查更新
                  </PillButton>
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
                      <div className="flex gap-2 shrink-0">
                        <PillButton
                          disabled={!!snap.updateDownload}
                          onClick={() => invoke("skip_update")}
                        >
                          跳过此版本
                        </PillButton>
                        <PillButton
                          variant="primary"
                          disabled={!!snap.updateDownload}
                          onClick={() => invoke("download_and_install_update")}
                        >
                          <Download className="w-3.5 h-3.5" />{" "}
                          {snap.updateDownload
                            ? `下载中 ${Math.round(snap.updateDownload.ratio * 100)}%`
                            : "下载并安装"}
                        </PillButton>
                      </div>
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
                            <button
                              type="button"
                              onClick={() => invoke("cancel_update_download")}
                              className="text-[#DC2626] dark:text-[#F87171] hover:underline cursor-pointer"
                            >
                              取消下载
                            </button>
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
                  label="自动更新"
                  desc="每 10 分钟后台检查更新；开启后空闲时自动静默下载并升级（不打断打字）"
                >
                  <ToggleSwitch
                    checked={cfg.autoUpdate}
                    onChange={(v) => saveUpdatePrefs({ autoUpdate: v })}
                  />
                </SettingRow>
                <SettingRow label="开源许可与引擎" desc="GPL-3.0-or-later · 内置 librime 1.18.0 + 雾凇拼音">
                  <PillButton onClick={() => invoke("open_data_dir")}>
                    <FolderOpen className="w-3.5 h-3.5" /> 打开数据目录
                  </PillButton>
                </SettingRow>
              </SettingCard>

              <CollapsibleSection
                title="自定义更新源"
                subtitle="留空默认使用 GitHub Releases，并自动复用下载镜像前缀"
              >
                <SettingRow label="更新清单 URL">
                  <div className="flex items-center gap-2">
                    <TextInput
                      className="w-72"
                      value={cfg.updateManifestUrl}
                      onChange={(v) => patchCfg({ updateManifestUrl: v })}
                      placeholder="https://example.com/update-manifest.json"
                    />
                    <PillButton variant="primary" onClick={() => saveUpdatePrefs()}>
                      保存
                    </PillButton>
                  </div>
                </SettingRow>
              </CollapsibleSection>

              <CollapsibleSection
                title="运行日志"
                subtitle="排障时可展开查看最近日志"
              >
                <div className="p-4">
                  <pre className="text-[11.5px] leading-relaxed text-[#4B5563] dark:text-[#9CA3AF] max-h-64 overflow-y-auto whitespace-pre-wrap font-mono">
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
