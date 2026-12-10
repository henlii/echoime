// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
import { useEffect, useRef, useState } from "react";
import { Download, KeyRound, Plus, RefreshCw, Trash2, Zap } from "lucide-react";
import {
  AppSnapshot,
  ConfiguredModelItem,
  DesktopConfig,
  ModelKind,
  ProviderTemplate,
  invoke,
  onHostEvent,
} from "../bridge";
import {
  CollapsibleSection,
  PillButton,
  SegmentedControl,
  SettingCard,
  SettingRow,
  StatusBadge,
  TextInput,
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
  const [subTab, setSubTab] = useState<"online" | "offline">("online");
  const models = snap.configuredModels ?? [];
  const templates = snap.providerTemplates ?? [];

  const [kindFilter, setKindFilter] = useState<"all" | ModelKind>("all");
  const [selectedId, setSelectedId] = useState<string>(() => models[0]?.id || "");
  const [creatingNew, setCreatingNew] = useState<boolean>(() => models.length === 0);

  // 右侧单条模型表单态（每一条对应一个供应商的一个模型）
  const [kind, setKind] = useState<ModelKind>("llm");
  const [providerId, setProviderId] = useState<string>("custom");
  const [providerName, setProviderName] = useState<string>("");
  const [name, setName] = useState<string>("");
  const [baseUrl, setBaseUrl] = useState<string>("");
  const [backupUrl, setBackupUrl] = useState<string>("");
  const [apiKeyInput, setApiKeyInput] = useState<string>("");
  const [clearApiKey, setClearApiKey] = useState<boolean>(false);
  const [copyKeyFromId, setCopyKeyFromId] = useState<string>("");
  const [modelInput, setModelInput] = useState<string>("");
  const [language, setLanguage] = useState<string>("zh");
  const [timeoutSec, setTimeoutSec] = useState<number>(20);

  const [fetchedByKey, setFetchedByKey] = useState<Record<string, string[]>>({});
  const [fetchingKey, setFetchingKey] = useState<string | null>(null);
  const [modelSearch, setModelSearch] = useState<string>("");
  const [asrOnlyAudio, setAsrOnlyAudio] = useState<boolean>(true);
  const fetchReqIdRef = useRef(0);

  const selected: ConfiguredModelItem | undefined = creatingNew
    ? undefined
    : models.find((m) => m.id === selectedId) ?? models[0];

  const currentFormKey = creatingNew ? `__new__:${baseUrl.trim()}` : selected?.id || "__none__";
  const remoteModels = fetchedByKey[currentFormKey] ?? [];
  const isFetchingCurrent = fetchingKey === currentFormKey;

  const filteredList =
    kindFilter === "all" ? models : models.filter((m) => m.kind === kindFilter);

  // 检测同 Base URL 下已保存 Key 的其他模型，支持一键复用 Key（不暴露明文）
  const reusableKeySource = (() => {
    const u = baseUrl.trim().toLowerCase();
    if (!u) return undefined;
    return models.find(
      (m) =>
        m.hasApiKey &&
        m.baseUrl.trim().toLowerCase() === u &&
        (creatingNew || m.id !== selected?.id)
    );
  })();

  const activeTemplate: ProviderTemplate | undefined = templates.find(
    (t) => t.id === providerId
  );

  useEffect(() => {
    const off = onHostEvent((ev) => {
      if (ev.type !== "provider_models") return;
      const p = ev.payload as {
        providerKey?: string;
        ok?: boolean;
        models?: string[];
      };
      const key = p?.providerKey || "";
      setFetchingKey((cur) => (cur === key ? null : cur));
      if (p?.ok && Array.isArray(p.models) && key) {
        const list = p.models;
        setFetchedByKey((prev) => ({ ...prev, [key]: list }));
        if (key === currentFormKey) {
          setModelSearch("");
          setAsrOnlyAudio(list.some(isLikelyAsrModel));
        }
      }
    });
    return off;
  }, [currentFormKey]);

  useEffect(() => {
    if (creatingNew) return;
    if (!selected) {
      if (models.length === 0) {
        setCreatingNew(true);
      }
      return;
    }
    if (selected.id !== selectedId) {
      setSelectedId(selected.id);
    }
    setKind(selected.kind);
    setProviderId(selected.providerId || "custom");
    setProviderName(selected.providerName || "");
    setName(selected.name);
    setBaseUrl(selected.baseUrl);
    setBackupUrl(selected.backupUrl || "");
    setApiKeyInput("");
    setClearApiKey(false);
    setCopyKeyFromId("");
    setModelInput(selected.model);
    setLanguage(selected.language || "zh");
    setTimeoutSec(selected.timeoutSec || 20);
  }, [selectedId, creatingNew, models.length]);

  const startNewModel = (defaultKind?: ModelKind) => {
    setCreatingNew(true);
    setKind(defaultKind ?? (kindFilter === "all" ? "llm" : kindFilter));
    setProviderId("custom");
    setProviderName("");
    setName("");
    setBaseUrl("");
    setBackupUrl("");
    setApiKeyInput("");
    setClearApiKey(false);
    setCopyKeyFromId("");
    setModelInput("");
    setLanguage("zh");
    setTimeoutSec(20);
    setModelSearch("");
  };

  const applyTemplate = (tpl: ProviderTemplate) => {
    setProviderId(tpl.id);
    setProviderName(tpl.name);
    setBaseUrl(tpl.baseUrl);
    const suggested = kind === "asr" ? tpl.asrModels[0] : tpl.llmModels[0];
    if (suggested && (!modelInput.trim() || creatingNew)) {
      setModelInput(suggested);
    }
    setCopyKeyFromId("");
  };

  const handleSave = async () => {
    const res = await invoke<{ id?: string }>("save_configured_model", {
      id: creatingNew ? "" : selected?.id || "",
      name: name.trim(),
      kind,
      providerId,
      providerName: providerName.trim(),
      baseUrl: baseUrl.trim(),
      backupUrl: backupUrl.trim(),
      apiKey: apiKeyInput.trim(),
      clearApiKey,
      copyKeyFromId,
      model: modelInput.trim(),
      language: language.trim() || "zh",
      timeoutSec,
    });
    setApiKeyInput("");
    setClearApiKey(false);
    setCopyKeyFromId("");
    if (creatingNew && res?.id) {
      setCreatingNew(false);
      setSelectedId(res.id);
    }
  };

  const handleDelete = async () => {
    if (creatingNew) {
      if (models.length > 0) {
        setCreatingNew(false);
        setSelectedId(models[0].id);
      }
      return;
    }
    if (!selected) return;
    await invoke("delete_configured_model", { id: selected.id });
    const remaining = models.filter((m) => m.id !== selected.id);
    if (remaining.length > 0) {
      setSelectedId(remaining[0].id);
    } else {
      startNewModel();
    }
  };

  const handleTest = async () => {
    await invoke("test_configured_model", {
      id: creatingNew ? "" : selected?.id || "",
      copyKeyFromId,
      kind,
      baseUrl: baseUrl.trim(),
      backupUrl: backupUrl.trim(),
      apiKey: apiKeyInput.trim(),
      clearApiKey,
      model: modelInput.trim(),
      timeoutSec,
    });
  };

  const handleFetchModels = async () => {
    const trimmedUrl = baseUrl.trim();
    if (!trimmedUrl) return;
    const reqId = String(++fetchReqIdRef.current);
    setFetchingKey(currentFormKey);
    try {
      await invoke("fetch_provider_models", {
        requestId: reqId,
        providerKey: currentFormKey,
        modelId: creatingNew ? "" : selected?.id || "",
        copyKeyFromId,
        baseUrl: trimmedUrl,
        backupUrl: backupUrl.trim(),
        apiKey: apiKeyInput.trim(),
        clearApiKey,
        timeoutSec,
      });
    } catch {
      setFetchingKey((cur) => (cur === currentFormKey ? null : cur));
    }
  };

  const asrAudioCount = remoteModels.filter(isLikelyAsrModel).length;
  const visibleRemoteModels = (() => {
    const base =
      kind === "asr" && asrOnlyAudio && asrAudioCount > 0
        ? remoteModels.filter(isLikelyAsrModel)
        : remoteModels;
    const q = modelSearch.trim().toLowerCase();
    if (!q) return base;
    return base.filter((m) => m.toLowerCase().includes(q));
  })();

  const templateSuggestions = activeTemplate
    ? kind === "asr"
      ? activeTemplate.asrModels
      : activeTemplate.llmModels
    : [];

  return (
    <>
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <SegmentedControl
          value={subTab}
          onChange={setSubTab}
          options={[
            { value: "online", label: "在线模型" },
            { value: "offline", label: "离线与语法模型" },
          ]}
        />
        <span className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF]">
          每条记录对应一个供应商的一个模型，配置好后在语音与 AI 页面直接选用
        </span>
      </div>

      {subTab === "online" ? (
        <div className="grid grid-cols-[248px_minmax(0,1fr)] gap-4 items-start">
          {/* 左侧：已配置的模型列表 */}
          <div className="rounded-xl bg-white dark:bg-[#1E2128] border border-[#ECEEF2] dark:border-[#2B2F3A] overflow-hidden">
            <div className="p-2.5 border-b border-[#F1F3F6] dark:border-[#262A34] space-y-2">
              <button
                type="button"
                onClick={() => startNewModel()}
                className="w-full flex items-center justify-center gap-1.5 h-8 px-2.5 rounded-lg text-[12.5px] font-medium whitespace-nowrap text-[#2563EB] dark:text-[#60A5FA] bg-[#EFF6FF] dark:bg-[#1E293B] hover:bg-[#DBEAFE] dark:hover:bg-[#263552] transition-colors cursor-pointer"
              >
                <Plus className="w-3.5 h-3.5" /> 添加模型
              </button>
              {models.length > 0 && (
                <div className="grid grid-cols-3 gap-1 p-0.5 rounded-lg bg-[#F5F6F8] dark:bg-[#242832] text-[11.5px]">
                  {(
                    [
                      ["all", `全部 (${models.length})`],
                      ["llm", "大模型"],
                      ["asr", "语音"],
                    ] as const
                  ).map(([val, label]) => (
                    <button
                      key={val}
                      type="button"
                      onClick={() => setKindFilter(val)}
                      className={`py-1 rounded-md font-medium transition-colors cursor-pointer whitespace-nowrap ${
                        kindFilter === val
                          ? "bg-white dark:bg-[#1E2128] text-[#2563EB] dark:text-[#60A5FA] shadow-xs"
                          : "text-[#6B7280] dark:text-[#9CA3AF]"
                      }`}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              )}
            </div>

            <div className="max-h-[500px] overflow-y-auto p-1.5 space-y-0.5">
              {filteredList.length === 0 ? (
                <div className="px-3 py-8 text-center text-[12px] text-[#9CA3AF] leading-relaxed">
                  {models.length === 0
                    ? "暂无已配置模型，请在右侧新增"
                    : "当前分类下暂无模型"}
                </div>
              ) : (
                filteredList.map((m) => {
                  const isSel = !creatingNew && selected?.id === m.id;
                  return (
                    <button
                      key={m.id}
                      type="button"
                      onClick={() => {
                        setCreatingNew(false);
                        setSelectedId(m.id);
                      }}
                      className={`w-full text-left px-2.5 py-2 rounded-lg transition-colors cursor-pointer ${
                        isSel
                          ? "bg-[#EFF6FF] dark:bg-[#1E293B] text-[#2563EB] dark:text-[#60A5FA]"
                          : "hover:bg-[#F5F6F8] dark:hover:bg-[#252933] text-[#1F2937] dark:text-[#E5E7EB]"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="text-[13px] font-medium truncate">
                          {m.name}
                        </span>
                        {m.hasApiKey && (
                          <span
                            className="w-1.5 h-1.5 rounded-full bg-[#10B981] shrink-0"
                            title="已配置 API Key"
                          />
                        )}
                      </div>
                      <div className="flex items-center gap-1.5 mt-1">
                        <span
                          className={`shrink-0 text-[10px] px-1.5 py-0.2 rounded font-medium ${
                            m.kind === "asr"
                              ? "bg-[#D1FAE5] dark:bg-[#065F46]/50 text-[#047857] dark:text-[#6EE7B7]"
                              : "bg-[#DBEAFE] dark:bg-[#1D4ED8]/40 text-[#1D4ED8] dark:text-[#93C5FD]"
                          }`}
                        >
                          {m.kind === "asr" ? "语音" : "LLM"}
                        </span>
                        <span className="text-[11px] text-[#6B7280] dark:text-[#9CA3AF] truncate">
                          {m.providerName ? `${m.providerName} · ` : ""}
                          {m.model}
                        </span>
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </div>

          {/* 右侧：新增或编辑单条模型 */}
          <SettingCard
            title={creatingNew ? "添加模型" : selected?.name || "编辑模型"}
            subtitle="每一条对应一个供应商的一个模型，同一供应商可添加多条"
            action={
              <div className="flex items-center gap-2">
                <PillButton onClick={handleTest} disabled={!baseUrl.trim()}>
                  <Zap className="w-3.5 h-3.5" /> 测试连通
                </PillButton>
                {(!creatingNew || models.length > 0) && (
                  <PillButton
                    variant={creatingNew ? "ghost" : "danger"}
                    onClick={handleDelete}
                  >
                    {creatingNew ? "取消" : "删除"}
                  </PillButton>
                )}
                <PillButton variant="primary" onClick={handleSave}>
                  保存
                </PillButton>
              </div>
            }
          >
            <div className="p-5 space-y-4">
              <div className="flex items-center justify-between gap-3 flex-wrap">
                <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                  模型类型
                </label>
                <SegmentedControl
                  value={kind}
                  onChange={setKind}
                  options={[
                    { value: "llm", label: "大模型（LLM）" },
                    { value: "asr", label: "语音识别（ASR）" },
                  ]}
                />
              </div>

              {/* 常用供应商快填模板 */}
              <div className="space-y-1.5">
                <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                  常用供应商模板（点击快填地址，也可直接自定义）
                </label>
                <div className="flex flex-wrap gap-1.5">
                  {templates
                    .filter((t) => kind === "llm" || t.supportsAsr)
                    .map((tpl) => (
                      <button
                        key={tpl.id}
                        type="button"
                        onClick={() => applyTemplate(tpl)}
                        className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                          providerId === tpl.id
                            ? "bg-[#EFF6FF] dark:bg-[#1E293B] border-[#2563EB] text-[#2563EB] dark:text-[#60A5FA] font-medium"
                            : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB] hover:border-[#93C5FD]"
                        }`}
                      >
                        {tpl.name}
                      </button>
                    ))}
                </div>
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1.5">
                  <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                    供应商名称
                  </label>
                  <TextInput
                    value={providerName}
                    onChange={setProviderName}
                    placeholder="例如：硅基流动 / DeepSeek / 自建网关"
                  />
                </div>
                <div className="space-y-1.5">
                  <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                    配置备注名（可选）
                  </label>
                  <TextInput
                    value={name}
                    onChange={setName}
                    placeholder="留空自动用「供应商 · 模型」"
                  />
                </div>
              </div>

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
                <div className="flex items-center justify-between gap-2 flex-wrap">
                  <label className="text-[12.5px] font-medium text-[#374151] dark:text-[#D1D5DB]">
                    API Key
                  </label>
                  <div className="flex items-center gap-3">
                    {reusableKeySource && !apiKeyInput && (
                      <button
                        type="button"
                        onClick={() => {
                          setCopyKeyFromId(reusableKeySource.id);
                          setClearApiKey(false);
                        }}
                        className="inline-flex items-center gap-1 text-[11.5px] text-[#2563EB] dark:text-[#60A5FA] hover:underline cursor-pointer"
                      >
                        <KeyRound className="w-3 h-3" />
                        {copyKeyFromId === reusableKeySource.id
                          ? `已选用「${reusableKeySource.name}」的 Key`
                          : `复用「${reusableKeySource.name}」的 Key`}
                      </button>
                    )}
                    {!creatingNew && selected?.hasApiKey && !clearApiKey && (
                      <button
                        type="button"
                        onClick={() => {
                          setClearApiKey(true);
                          setApiKeyInput("");
                          setCopyKeyFromId("");
                        }}
                        className="text-[11.5px] text-[#DC2626] dark:text-[#F87171] hover:underline cursor-pointer"
                      >
                        清除已存 Key
                      </button>
                    )}
                  </div>
                </div>
                <TextInput
                  type="password"
                  value={apiKeyInput}
                  onChange={(v) => {
                    setApiKeyInput(v);
                    if (v) {
                      setClearApiKey(false);
                      setCopyKeyFromId("");
                    }
                  }}
                  placeholder={
                    copyKeyFromId && reusableKeySource
                      ? `保存时将复用「${reusableKeySource.name}」的 API Key`
                      : !creatingNew && selected?.hasApiKey && !clearApiKey
                      ? `已保存（${selected.apiKeyMask}），留空保持不变`
                      : "输入 API Key（本地 Ollama 可留空）"
                  }
                />
              </div>

              {/* 单模型 ID 与在线获取 */}
              <div className="rounded-xl p-3.5 bg-[#F8FAFC] dark:bg-[#242832] border border-[#ECEEF2] dark:border-[#2E3340] space-y-2.5">
                <div className="flex items-center justify-between gap-2 flex-wrap">
                  <span className="text-[13px] font-semibold whitespace-nowrap">
                    模型 ID
                  </span>
                  <PillButton
                    disabled={isFetchingCurrent || !baseUrl.trim()}
                    onClick={handleFetchModels}
                  >
                    <RefreshCw
                      className={`w-3.5 h-3.5 ${isFetchingCurrent ? "animate-spin" : ""}`}
                    />
                    {isFetchingCurrent ? "获取中…" : "获取模型"}
                  </PillButton>
                </div>

                {remoteModels.length > 0 ? (
                  <div className="space-y-2 rounded-lg p-2.5 bg-white/80 dark:bg-[#1A1D24] border border-[#E5E7EB] dark:border-[#303543]">
                    <div className="flex items-center justify-between gap-2 flex-wrap">
                      <span className="text-[11.5px] text-[#6B7280] dark:text-[#9CA3AF]">
                        远端模型（共 {remoteModels.length} 个，当前显示 {visibleRemoteModels.length} 个）
                      </span>
                      <div className="flex items-center gap-3">
                        {kind === "asr" && asrAudioCount > 0 && (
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
                        <button
                          type="button"
                          onClick={() =>
                            setFetchedByKey((prev) => {
                              const next = { ...prev };
                              delete next[currentFormKey];
                              return next;
                            })
                          }
                          className="text-[11.5px] text-[#6B7280] hover:text-[#111827] dark:hover:text-[#F3F4F6] cursor-pointer"
                        >
                          收起列表
                        </button>
                      </div>
                    </div>
                    <TextInput
                      value={modelSearch}
                      onChange={setModelSearch}
                      placeholder={
                        kind === "asr"
                          ? "搜索语音模型名，例如 whisper / sensevoice…"
                          : "搜索模型名，例如 qwen / deepseek / gpt…"
                      }
                    />
                    <div className="max-h-44 overflow-y-auto flex flex-wrap gap-1.5 pt-0.5">
                      {visibleRemoteModels.slice(0, MAX_RENDERED_REMOTE_MODELS).map((m) => (
                        <button
                          key={m}
                          type="button"
                          onClick={() => setModelInput(m)}
                          className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                            modelInput === m
                              ? "bg-[#EFF6FF] dark:bg-[#1E293B] border-[#2563EB] text-[#2563EB] dark:text-[#60A5FA] font-medium"
                              : "bg-white dark:bg-[#1E2128] border-[#E5E7EB] dark:border-[#343946] text-[#4B5563] dark:text-[#D1D5DB] hover:border-[#93C5FD]"
                          }`}
                        >
                          {m}
                        </button>
                      ))}
                      {visibleRemoteModels.length === 0 && (
                        <span className="text-[12px] text-[#9CA3AF] py-1">
                          无匹配模型，可清空搜索词或直接手动输入
                        </span>
                      )}
                    </div>
                  </div>
                ) : (
                  templateSuggestions.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {templateSuggestions.map((m) => (
                        <button
                          key={m}
                          type="button"
                          onClick={() => setModelInput(m)}
                          className={`px-2.5 py-1 rounded-md text-[12px] border transition-colors cursor-pointer ${
                            modelInput === m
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

                <div className={kind === "asr" ? "grid grid-cols-[1fr_96px] gap-2" : ""}>
                  <TextInput
                    value={modelInput}
                    onChange={setModelInput}
                    placeholder={
                      kind === "asr"
                        ? "选择上方模型或手动输入（如 whisper-1）"
                        : "选择上方模型或手动输入（如 deepseek-chat）"
                    }
                  />
                  {kind === "asr" && (
                    <TextInput
                      value={language}
                      onChange={setLanguage}
                      placeholder="语言 zh"
                    />
                  )}
                </div>
              </div>

              <CollapsibleSection
                title="备用地址与超时（可选）"
                subtitle="主地址不可达时自动切换到备用地址"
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
                        <span className="min-w-0 truncate text-[13.5px] font-semibold">
                          {m.name}
                        </span>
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
            <SettingRow label="云端同步 AI 模型配置" desc="在多台设备间复用在线模型配置">
              <div className="flex items-center gap-2">
                <label className="shrink-0 whitespace-nowrap flex items-center gap-1.5 text-[12px] text-[#6B7280] cursor-pointer">
                  <input
                    type="checkbox"
                    checked={includeCloudKeys}
                    onChange={(e) => setIncludeCloudKeys(e.target.checked)}
                  />
                  包含 Key
                </label>
                <PillButton
                  onClick={() =>
                    invoke("push_ai_profile", { includeKeys: includeCloudKeys })
                  }
                >
                  上传
                </PillButton>
                <PillButton onClick={() => invoke("pull_ai_profile")}>
                  拉取
                </PillButton>
              </div>
            </SettingRow>
          </CollapsibleSection>
        </>
      )}
    </>
  );
}
