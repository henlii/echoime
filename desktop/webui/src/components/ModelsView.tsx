// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
import { useEffect, useRef, useState } from "react";
import { Check, Download, Plus, RefreshCw, Trash2, Zap } from "lucide-react";
import { AppSnapshot, DesktopConfig, ModelProvider, invoke, onHostEvent } from "../bridge";
import {
  CollapsibleSection,
  PillButton,
  SegmentedControl,
  SettingCard,
  SettingRow,
  StatusBadge,
  TextInput,
  ToggleSwitch,
} from "./SettingUi";

const ASR_MODEL_RE =
  /whisper|asr|transcribe|sensevoice|speech|audio|stt|paraformer|funasr|telespeech|voxtral/i;

function isLikelyAsrModel(id: string): boolean {
  return ASR_MODEL_RE.test(id);
}

const MAX_RENDERED_REMOTE_MODELS = 120;

export function ModelsView({
  snap,
  cfg,
  patchCfg,
  saveModelConfig,
  includeCloudKeys,
  setIncludeCloudKeys,
}: {
  snap: AppSnapshot;
  cfg: DesktopConfig;
  patchCfg: (patch: Partial<DesktopConfig>) => void;
  saveModelConfig: (override?: Partial<DesktopConfig>) => Promise<void>;
  includeCloudKeys: boolean;
  setIncludeCloudKeys: (v: boolean) => void;
}) {
  const [subTab, setSubTab] = useState<"providers" | "offline">("providers");
  const providers = snap.providers ?? [];
  const [selectedId, setSelectedId] = useState<string>(
    () => snap.activeLlmProviderId || providers[0]?.id || "siliconflow"
  );
  const [creatingNew, setCreatingNew] = useState(false);

  // 右侧表单编辑态
  const [name, setName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [backupUrl, setBackupUrl] = useState("");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [clearApiKey, setClearApiKey] = useState(false);
  const [llmModelInput, setLlmModelInput] = useState("");
  const [asrModelInput, setAsrModelInput] = useState("");
  const [supportsAsr, setSupportsAsr] = useState(false);
  const [language, setLanguage] = useState("zh");
  const [timeoutSec, setTimeoutSec] = useState(20);
  const [fetchedByKey, setFetchedByKey] = useState<Record<string, string[]>>({});
  const [fetchingKey, setFetchingKey] = useState<string | null>(null);
  const [llmSearch, setLlmSearch] = useState("");
  const [asrSearch, setAsrSearch] = useState("");
  const [asrOnlyAudio, setAsrOnlyAudio] = useState(true);
  const fetchReqIdRef = useRef(0);

  const selected: ModelProvider | undefined = creatingNew
    ? undefined
    : providers.find((p) => p.id === selectedId) ?? providers[0];
  const currentProviderKey = creatingNew ? "__new__" : selected?.id || "__none__";
  const remoteModels = fetchedByKey[currentProviderKey] ?? [];
  const isFetchingCurrent = fetchingKey === currentProviderKey;

  useEffect(() => {
    const off = onHostEvent((ev) => {
      if (ev.type !== "provider_models") return;
      const p = ev.payload as {
        requestId?: string;
        providerKey?: string;
        ok?: boolean;
        models?: string[];
      };
      const key = p?.providerKey || "";
      setFetchingKey((cur) => (cur === key ? null : cur));
      if (p?.ok && Array.isArray(p.models) && key) {
        const list = p.models;
        setFetchedByKey((prev) => ({ ...prev, [key]: list }));
        if (key === currentProviderKey) {
          setLlmSearch("");
          setAsrSearch("");
          setAsrOnlyAudio(list.some(isLikelyAsrModel));
        }
      }
    });
    return off;
  }, [currentProviderKey]);

  useEffect(() => {
    if (creatingNew) return;
    if (!selected) return;
    if (selected.id !== selectedId) {
      setSelectedId(selected.id);
    }
    setName(selected.name);
    setBaseUrl(selected.baseUrl);
    setBackupUrl(selected.backupUrl || "");
    setApiKeyInput("");
    setClearApiKey(false);
    setLlmModelInput(
      selected.id === snap.activeLlmProviderId && cfg.llmModel
        ? cfg.llmModel
        : selected.llmModels[0] || ""
    );
    setAsrModelInput(
      selected.id === snap.activeAsrProviderId && cfg.asrModel
        ? cfg.asrModel
        : selected.asrModels[0] || ""
    );
    setSupportsAsr(selected.supportsAsr);
    setLanguage(selected.language || "zh");
    setTimeoutSec(selected.timeoutSec || 20);
  }, [selectedId, creatingNew, snap.activeLlmProviderId, snap.activeAsrProviderId]);

  const startNewProvider = () => {
    setCreatingNew(true);
    setName("");
    setBaseUrl("");
    setBackupUrl("");
    setApiKeyInput("");
    setClearApiKey(false);
    setLlmModelInput("");
    setAsrModelInput("");
    setSupportsAsr(false);
    setLanguage("zh");
    setTimeoutSec(20);
  };

  const buildPayload = () => {
    const llmModels = selected?.llmModels ? [...selected.llmModels] : [];
    const trimmedLlm = llmModelInput.trim();
    if (trimmedLlm && !llmModels.includes(trimmedLlm)) {
      llmModels.unshift(trimmedLlm);
    }
    const asrModels = selected?.asrModels ? [...selected.asrModels] : [];
    const trimmedAsr = asrModelInput.trim();
    if (trimmedAsr && !asrModels.includes(trimmedAsr)) {
      asrModels.unshift(trimmedAsr);
    }
    return {
      id: creatingNew ? "" : selected?.id || "",
      name: name.trim() || (creatingNew ? "自定义服务商" : selected?.name || ""),
      baseUrl: baseUrl.trim(),
      backupUrl: backupUrl.trim(),
      apiKey: apiKeyInput.trim(),
      clearApiKey,
      llmModels,
      asrModels,
      supportsAsr,
      language: language.trim() || "zh",
      timeoutSec,
    };
  };

  const handleSave = async () => {
    const res = await invoke<{ id?: string }>("save_provider", buildPayload());
    setApiKeyInput("");
    setClearApiKey(false);
    if (creatingNew && res?.id) {
      setCreatingNew(false);
      setSelectedId(res.id);
    }
  };

  const handleSetActive = async (role: "llm" | "asr") => {
    let targetId = selected?.id || "";
    if (creatingNew) {
      const saved = await invoke<{ id?: string }>("save_provider", buildPayload());
      if (!saved?.id) return;
      targetId = saved.id;
      setCreatingNew(false);
      setSelectedId(saved.id);
    }
    await invoke("set_active_provider", {
      role,
      providerId: targetId,
      model: role === "asr" ? asrModelInput.trim() : llmModelInput.trim(),
      language: language.trim() || "zh",
      baseUrl: baseUrl.trim(),
      backupUrl: backupUrl.trim(),
      apiKey: apiKeyInput.trim(),
      clearApiKey,
    });
    setApiKeyInput("");
    setClearApiKey(false);
  };

  const handleTest = async (role: "llm" | "asr") => {
    await invoke("test_provider", {
      role,
      providerId: creatingNew ? "" : selected?.id || "",
      baseUrl: baseUrl.trim(),
      backupUrl: backupUrl.trim(),
      apiKey: apiKeyInput.trim(),
    });
  };

  const handleFetchModels = async () => {
    const trimmedUrl = baseUrl.trim();
    if (!trimmedUrl) return;
    const reqId = String(++fetchReqIdRef.current);
    setFetchingKey(currentProviderKey);
    try {
      await invoke("fetch_provider_models", {
        requestId: reqId,
        providerKey: currentProviderKey,
        providerId: creatingNew ? "" : selected?.id || "",
        baseUrl: trimmedUrl,
        backupUrl: backupUrl.trim(),
        apiKey: apiKeyInput.trim(),
        clearApiKey,
        timeoutSec,
      });
    } catch {
      setFetchingKey((cur) => (cur === currentProviderKey ? null : cur));
    }
  };

  const llmFiltered = (() => {
    const q = llmSearch.trim().toLowerCase();
    if (!q) return remoteModels;
    return remoteModels.filter((m) => m.toLowerCase().includes(q));
  })();

  const asrAudioCount = remoteModels.filter(isLikelyAsrModel).length;
  const asrFiltered = (() => {
    const base = asrOnlyAudio && asrAudioCount > 0 ? remoteModels.filter(isLikelyAsrModel) : remoteModels;
    const q = asrSearch.trim().toLowerCase();
    if (!q) return base;
    return base.filter((m) => m.toLowerCase().includes(q));
  })();

  const handleDeleteOrReset = async () => {
    if (creatingNew) {
      setCreatingNew(false);
      return;
    }
    if (!selected) return;
    await invoke("delete_provider", { id: selected.id });
    if (!selected.builtIn) {
      setSelectedId(providers[0]?.id || "siliconflow");
    }
  };

  return (
    <>
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <SegmentedControl
          value={subTab}
          onChange={setSubTab}
          options={[
            { value: "providers", label: "在线服务商（Provider）" },
            { value: "offline", label: "离线与语法模型" },
          ]}
        />
        <span className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF]">
          所有 OpenAI 兼容接口均支持自由配置与主备切换
        </span>
      </div>

      {subTab === "providers" ? (
        <>
          {/* 当前生效模型总览条 */}
          <SettingCard title="当前生效模型">
            <SettingRow
              label="默认大模型（LLM）"
              desc={snap.activeLlmSummary || "未配置"}
            >
              <PillButton onClick={() => invoke("test_llm")}>
                <Zap className="w-3.5 h-3.5" /> 测大模型
              </PillButton>
            </SettingRow>
            <SettingRow
              label="默认语音识别（ASR）"
              desc={snap.activeAsrSummary || "未配置"}
            >
              <PillButton onClick={() => invoke("test_asr")}>
                <Zap className="w-3.5 h-3.5" /> 测语音
              </PillButton>
            </SettingRow>
          </SettingCard>

          {/* Agent 风格双栏 Provider 配置 */}
          <div className="grid grid-cols-[232px_minmax(0,1fr)] gap-4 items-start">
            {/* 左侧 Provider 列表 */}
            <div className="rounded-xl bg-white dark:bg-[#1E2128] border border-[#ECEEF2] dark:border-[#2B2F3A] overflow-hidden">
              <div className="p-2.5 border-b border-[#F1F3F6] dark:border-[#262A34]">
                <button
                  type="button"
                  onClick={startNewProvider}
                  className="w-full flex items-center justify-center gap-1.5 h-8 px-2.5 rounded-lg text-[12.5px] font-medium whitespace-nowrap text-[#2563EB] dark:text-[#60A5FA] bg-[#EFF6FF] dark:bg-[#1E293B] hover:bg-[#DBEAFE] dark:hover:bg-[#263552] transition-colors cursor-pointer"
                >
                  <Plus className="w-3.5 h-3.5" /> 新增自定义 Provider
                </button>
              </div>
              <div className="max-h-[460px] overflow-y-auto p-1.5 space-y-0.5">
                {providers.map((p) => {
                  const isSel = !creatingNew && selected?.id === p.id;
                  const isLlm = snap.activeLlmProviderId === p.id;
                  const isAsr = snap.activeAsrProviderId === p.id;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => {
                        setCreatingNew(false);
                        setSelectedId(p.id);
                      }}
                      className={`w-full text-left px-2.5 py-2 rounded-lg transition-colors cursor-pointer ${
                        isSel
                          ? "bg-[#EFF6FF] dark:bg-[#1E293B] text-[#2563EB] dark:text-[#60A5FA]"
                          : "hover:bg-[#F5F6F8] dark:hover:bg-[#252933] text-[#1F2937] dark:text-[#E5E7EB]"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="text-[13px] font-medium truncate">
                          {p.name}
                        </span>
                        {p.hasApiKey && (
                          <span
                            className="w-1.5 h-1.5 rounded-full bg-[#10B981] shrink-0"
                            title="已配置 API Key"
                          />
                        )}
                      </div>
                      <div className="flex items-center gap-1 mt-1 flex-wrap">
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[#F3F4F6] dark:bg-[#2B303C] text-[#6B7280] dark:text-[#9CA3AF]">
                          LLM
                        </span>
                        {p.supportsAsr && (
                          <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[#F3F4F6] dark:bg-[#2B303C] text-[#6B7280] dark:text-[#9CA3AF]">
                            ASR
                          </span>
                        )}
                        {isLlm && (
                          <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[#DBEAFE] dark:bg-[#1D4ED8]/40 text-[#1D4ED8] dark:text-[#93C5FD] font-medium">
                            默认 LLM
                          </span>
                        )}
                        {isAsr && (
                          <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[#D1FAE5] dark:bg-[#065F46]/50 text-[#047857] dark:text-[#6EE7B7] font-medium">
                            默认语音
                          </span>
                        )}
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* 右侧选中 Provider 配置卡 */}
            <SettingCard
              title={
                creatingNew
                  ? "新增自定义服务商（OpenAI 兼容）"
                  : selected?.name || "服务商配置"
              }
              subtitle={
                creatingNew
                  ? "填写自建网关 / OneAPI / 中转站地址与密钥"
                  : selected?.note || "内置常用端点，可直接填入 API Key 启用或改为自定义反代地址"
              }
              action={
                <div className="flex items-center gap-2">
                  <PillButton variant="ghost" onClick={handleDeleteOrReset}>
                    {creatingNew
                      ? "取消"
                      : selected?.builtIn
                      ? "恢复默认"
                      : "删除"}
                  </PillButton>
                  <PillButton variant="primary" onClick={handleSave}>
                    保存配置
                  </PillButton>
                </div>
              }
            >
              <div className="p-5 space-y-4">
                {(creatingNew || !selected?.builtIn) && (
                  <div className="space-y-1.5">
                    <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                      服务商名称
                    </label>
                    <TextInput
                      value={name}
                      onChange={setName}
                      placeholder="例如：我的 OneAPI / 公司内网网关"
                    />
                  </div>
                )}

                <div className="space-y-1.5">
                  <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                    API 接口地址（Base URL）
                  </label>
                  <TextInput
                    value={baseUrl}
                    onChange={setBaseUrl}
                    placeholder="https://api.example.com/v1"
                  />
                </div>

                <div className="space-y-1.5">
                  <div className="flex items-center justify-between">
                    <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                      API Key
                    </label>
                    {!creatingNew && selected?.hasApiKey && !clearApiKey && (
                      <button
                        type="button"
                        onClick={() => {
                          setClearApiKey(true);
                          setApiKeyInput("");
                        }}
                        className="text-[11.5px] text-[#DC2626] dark:text-[#F87171] hover:underline cursor-pointer"
                      >
                        清除已存 Key
                      </button>
                    )}
                  </div>
                  <TextInput
                    type="password"
                    value={apiKeyInput}
                    onChange={(v) => {
                      setApiKeyInput(v);
                      if (v) setClearApiKey(false);
                    }}
                    placeholder={
                      !creatingNew && selected?.hasApiKey && !clearApiKey
                        ? `已保存（${selected.apiKeyMask}），留空保持不变`
                        : "输入该服务商的 API Key（本地 Ollama 可留空）"
                    }
                  />
                </div>

                {/* 大模型 LLM 选择区 */}
                <div className="rounded-xl p-3.5 bg-[#F8FAFC] dark:bg-[#242832] border border-[#ECEEF2] dark:border-[#2E3340] space-y-2.5">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <span className="text-[13px] font-semibold whitespace-nowrap">大模型（LLM）</span>
                    <div className="shrink-0 flex items-center gap-2">
                      <PillButton
                        disabled={isFetchingCurrent || !baseUrl.trim()}
                        onClick={handleFetchModels}
                      >
                        <RefreshCw
                          className={`w-3.5 h-3.5 ${isFetchingCurrent ? "animate-spin" : ""}`}
                        />
                        {isFetchingCurrent ? "获取中…" : "获取模型"}
                      </PillButton>
                      <PillButton onClick={() => handleTest("llm")}>
                        测试连通
                      </PillButton>
                      <PillButton
                        variant="primary"
                        onClick={() => handleSetActive("llm")}
                      >
                        <Check className="w-3.5 h-3.5" /> 设为默认大模型
                      </PillButton>
                    </div>
                  </div>
                  {remoteModels.length > 0 ? (
                    <div className="space-y-2 rounded-lg p-2.5 bg-white/80 dark:bg-[#1A1D24] border border-[#E5E7EB] dark:border-[#303543]">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[11.5px] text-[#6B7280] dark:text-[#9CA3AF]">
                          远端模型（共 {remoteModels.length} 个{llmSearch.trim() ? `，匹配 ${llmFiltered.length} 个` : ""}）
                        </span>
                        <button
                          type="button"
                          onClick={() =>
                            setFetchedByKey((prev) => {
                              const next = { ...prev };
                              delete next[currentProviderKey];
                              return next;
                            })
                          }
                          className="text-[11.5px] text-[#6B7280] hover:text-[#111827] dark:hover:text-[#F3F4F6] cursor-pointer"
                        >
                          收起列表
                        </button>
                      </div>
                      <TextInput
                        value={llmSearch}
                        onChange={setLlmSearch}
                        placeholder="搜索模型名，例如 qwen / deepseek / gpt…"
                      />
                      <div className="max-h-44 overflow-y-auto flex flex-wrap gap-1.5 pt-0.5">
                        {llmFiltered.slice(0, MAX_RENDERED_REMOTE_MODELS).map((m) => (
                          <button
                            key={m}
                            type="button"
                            onClick={() => setLlmModelInput(m)}
                            className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                              llmModelInput === m
                                ? "bg-[#EFF6FF] dark:bg-[#1E293B] border-[#2563EB] text-[#2563EB] dark:text-[#60A5FA] font-medium"
                                : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB] hover:border-[#93C5FD]"
                            }`}
                          >
                            {m}
                          </button>
                        ))}
                        {llmFiltered.length === 0 && (
                          <span className="text-[12px] text-[#9CA3AF] py-1">
                            无匹配模型，可清空搜索词或直接手动输入
                          </span>
                        )}
                      </div>
                      {llmFiltered.length > MAX_RENDERED_REMOTE_MODELS && (
                        <div className="text-[11px] text-[#9CA3AF]">
                          仅展示前 {MAX_RENDERED_REMOTE_MODELS} 项，输入关键词可进一步筛选
                        </div>
                      )}
                    </div>
                  ) : (
                    !creatingNew &&
                    selected &&
                    selected.llmModels.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {selected.llmModels.map((m) => (
                          <button
                            key={m}
                            type="button"
                            onClick={() => setLlmModelInput(m)}
                            className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                              llmModelInput === m
                                ? "bg-[#EFF6FF] dark:bg-[#1E293B] border-[#2563EB] text-[#2563EB] dark:text-[#60A5FA] font-medium"
                                : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB] hover:border-[#93C5FD]"
                            }`}
                          >
                            {m}
                          </button>
                        ))}
                      </div>
                    )
                  )}
                  <TextInput
                    value={llmModelInput}
                    onChange={setLlmModelInput}
                    placeholder="选择上方模型或手动输入模型名"
                  />
                </div>

                {/* 在线语音 ASR 选择区 */}
                <div className="rounded-xl p-3.5 bg-[#F8FAFC] dark:bg-[#242832] border border-[#ECEEF2] dark:border-[#2E3340] space-y-2.5">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <div className="flex items-center gap-2.5">
                      <span className="text-[13px] font-semibold whitespace-nowrap">
                        在线语音识别（ASR）
                      </span>
                      <ToggleSwitch
                        checked={supportsAsr}
                        onChange={setSupportsAsr}
                      />
                    </div>
                    {supportsAsr && (
                      <div className="shrink-0 flex items-center gap-2">
                        <PillButton
                          disabled={isFetchingCurrent || !baseUrl.trim()}
                          onClick={handleFetchModels}
                        >
                          <RefreshCw
                            className={`w-3.5 h-3.5 ${isFetchingCurrent ? "animate-spin" : ""}`}
                          />
                          {isFetchingCurrent ? "获取中…" : "获取模型"}
                        </PillButton>
                        <PillButton onClick={() => handleTest("asr")}>
                          测试语音
                        </PillButton>
                        <PillButton
                          variant="primary"
                          onClick={() => handleSetActive("asr")}
                        >
                          <Check className="w-3.5 h-3.5" /> 设为默认在线语音
                        </PillButton>
                      </div>
                    )}
                  </div>
                  {supportsAsr && (
                    <>
                      {remoteModels.length > 0 ? (
                        <div className="space-y-2 rounded-lg p-2.5 bg-white/80 dark:bg-[#1A1D24] border border-[#E5E7EB] dark:border-[#303543]">
                          <div className="flex items-center justify-between gap-2 flex-wrap">
                            <span className="text-[11.5px] text-[#6B7280] dark:text-[#9CA3AF]">
                              远端模型（共 {remoteModels.length} 个，当前显示 {asrFiltered.length} 个）
                            </span>
                            {asrAudioCount > 0 && (
                              <button
                                type="button"
                                onClick={() => setAsrOnlyAudio((v) => !v)}
                                className="text-[11.5px] text-[#2563EB] dark:text-[#60A5FA] hover:underline cursor-pointer"
                              >
                                {asrOnlyAudio
                                  ? `显示全部（${remoteModels.length}）`
                                  : `仅看语音（${asrAudioCount}）`}
                              </button>
                            )}
                          </div>
                          <TextInput
                            value={asrSearch}
                            onChange={setAsrSearch}
                            placeholder="搜索语音模型名，例如 whisper / sensevoice…"
                          />
                          <div className="max-h-36 overflow-y-auto flex flex-wrap gap-1.5 pt-0.5">
                            {asrFiltered.slice(0, MAX_RENDERED_REMOTE_MODELS).map((m) => (
                              <button
                                key={m}
                                type="button"
                                onClick={() => setAsrModelInput(m)}
                                className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                                  asrModelInput === m
                                    ? "bg-[#ECFDF5] dark:bg-[#122D24] border-[#10B981] text-[#059669] dark:text-[#34D399] font-medium"
                                    : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB]"
                                }`}
                              >
                                {m}
                              </button>
                            ))}
                            {asrFiltered.length === 0 && (
                              <span className="text-[12px] text-[#9CA3AF] py-1">
                                无匹配模型，可切换「显示全部」或手动输入
                              </span>
                            )}
                          </div>
                        </div>
                      ) : (
                        !creatingNew &&
                        selected &&
                        selected.asrModels.length > 0 && (
                          <div className="flex flex-wrap gap-1.5">
                            {selected.asrModels.map((m) => (
                              <button
                                key={m}
                                type="button"
                                onClick={() => setAsrModelInput(m)}
                                className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                                  asrModelInput === m
                                    ? "bg-[#ECFDF5] dark:bg-[#122D24] border-[#10B981] text-[#059669] dark:text-[#34D399] font-medium"
                                    : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB]"
                                }`}
                              >
                                {m}
                              </button>
                            ))}
                          </div>
                        )
                      )}
                      <div className="grid grid-cols-[1fr_96px] gap-2">
                        <TextInput
                          value={asrModelInput}
                          onChange={setAsrModelInput}
                          placeholder="语音模型名（如 whisper-1）"
                        />
                        <TextInput
                          value={language}
                          onChange={setLanguage}
                          placeholder="语言 zh"
                        />
                      </div>
                    </>
                  )}
                </div>

                <CollapsibleSection
                  title="备用地址与超时（可选）"
                  subtitle="主地址不可达时自动故障转移到备用地址"
                >
                  <SettingRow label="备用 Base URL">
                    <TextInput
                      className="w-64"
                      value={backupUrl}
                      onChange={setBackupUrl}
                      placeholder="留空不启用备用地址"
                    />
                  </SettingRow>
                  <SettingRow label="请求超时（秒）">
                    <TextInput
                      className="w-24"
                      value={String(timeoutSec)}
                      onChange={(v) =>
                        setTimeoutSec(Math.max(5, Math.min(120, Number(v) || 20)))
                      }
                    />
                  </SettingRow>
                </CollapsibleSection>
              </div>
            </SettingCard>
          </div>
        </>
      ) : (
        <>
          <SettingCard title="万象语法与离线语音模型" subtitle={snap.modelEnvSummary}>
            <div className="p-5 space-y-4">
              {snap.modelDownload && (
                <div className="rounded-lg bg-[#EFF6FF] dark:bg-[#1E293B] p-3 space-y-1.5">
                  <div className="flex justify-between text-[12.5px] text-[#2563EB] dark:text-[#93C5FD]">
                    <span>
                      {snap.modelDownload.label} · {snap.modelDownload.stage}（
                      {Math.round(snap.modelDownload.ratio * 100)}%）
                    </span>
                    <button
                      type="button"
                      onClick={() => invoke("cancel_model_download")}
                      className="underline cursor-pointer"
                    >
                      取消
                    </button>
                  </div>
                  <div className="h-1.5 rounded-full bg-white/70 dark:bg-black/30 overflow-hidden">
                    <div
                      className="h-full bg-[#2563EB] transition-all"
                      style={{
                        width: `${Math.round(snap.modelDownload.ratio * 100)}%`,
                      }}
                    />
                  </div>
                </div>
              )}

              <div className="grid grid-cols-2 gap-3">
                {[...snap.grammarModels, ...snap.offlineAsrModels].map((m) => (
                  <div
                    key={m.id}
                    className="rounded-xl p-3.5 bg-[#F8FAFC] dark:bg-[#242832] border border-[#ECEEF2] dark:border-[#2E3340] flex flex-col justify-between gap-2.5"
                  >
                    <div>
                      <div className="flex items-center justify-between gap-2">
                        <span className="min-w-0 truncate text-[13.5px] font-semibold">{m.name}</span>
                        <span className="shrink-0 whitespace-nowrap text-[11px] px-2 py-0.5 rounded-full bg-white dark:bg-[#1E2128] text-[#6B7280] border border-[#E5E7EB] dark:border-[#343946]">
                          {m.sizeLabel}
                        </span>
                      </div>
                      <p className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF] mt-1">
                        {m.description}
                      </p>
                    </div>
                    <div className="flex items-center gap-2">
                      {!m.installed ? (
                        <PillButton
                          variant="primary"
                          onClick={() => invoke("download_model", { id: m.id })}
                        >
                          <Download className="w-3.5 h-3.5" /> 下载
                        </PillButton>
                      ) : m.active ? (
                        <StatusBadge ok label="已启用" />
                      ) : (
                        <PillButton
                          variant="primary"
                          onClick={() => invoke("activate_model", { id: m.id })}
                        >
                          启用
                        </PillButton>
                      )}
                      {m.installed && (
                        <PillButton
                          variant="danger"
                          onClick={() => invoke("delete_model", { id: m.id })}
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </PillButton>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </SettingCard>

          <CollapsibleSection
            title="下载加速与多端配置同步"
            subtitle="GitHub 镜像前缀与云端同步模型配置"
          >
            <SettingRow label="GitHub 下载镜像前缀" desc="国内下载慢时可填镜像前缀，留空直连">
              <div className="flex gap-2">
                <TextInput
                  className="w-64"
                  value={cfg.modelMirrorPrefix}
                  onChange={(v) => patchCfg({ modelMirrorPrefix: v })}
                  placeholder="https://ghproxy.example.com"
                />
                <PillButton variant="primary" onClick={() => saveModelConfig()}>
                  保存
                </PillButton>
              </div>
            </SettingRow>
            <SettingRow label="云端同步 AI 模型配置" desc="在多台设备间复用在线模型端点">
              <div className="flex items-center gap-2">
                <label className="shrink-0 whitespace-nowrap flex items-center gap-1.5 text-[12px] text-[#6B7280] cursor-pointer">
                  <input
                    type="checkbox"
                    checked={includeCloudKeys}
                    onChange={(e) => setIncludeCloudKeys(e.target.checked)}
                  />
                  含 API Key
                </label>
                <PillButton
                  onClick={() =>
                    invoke("push_ai_profile", { includeKeys: includeCloudKeys })
                  }
                >
                  推送到云端
                </PillButton>
                <PillButton onClick={() => invoke("pull_ai_profile")}>
                  从云端拉取
                </PillButton>
              </div>
            </SettingRow>
          </CollapsibleSection>
        </>
      )}
    </>
  );
}
