// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors

import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Copy,
  FileText,
  FolderOpen,
  Image as ImageIcon,
  Laptop,
  Link2,
  Paperclip,
  RefreshCw,
  Send,
  Smartphone,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { AppSnapshot, TransferChatMessage, invoke } from "../bridge";

interface Props {
  snap: AppSnapshot;
  initialPeerId?: string | null;
  toastText?: string | null;
}

function fmtTime(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

function extBadge(fileName: string): { label: string; bg: string } {
  const ext = (fileName.split(".").pop() || "").toLowerCase();
  if (ext === "pdf") return { label: "PDF", bg: "#EF4444" };
  if (["doc", "docx"].includes(ext)) return { label: "DOC", bg: "#2563EB" };
  if (["xls", "xlsx", "csv"].includes(ext)) return { label: "XLS", bg: "#10B981" };
  if (["zip", "rar", "7z", "tar", "gz"].includes(ext)) return { label: "ZIP", bg: "#F59E0B" };
  if (ext === "apk") return { label: "APK", bg: "#07C160" };
  if (["png", "jpg", "jpeg", "webp", "gif"].includes(ext)) return { label: "IMG", bg: "#8B5CF6" };
  return { label: ext.slice(0, 4).toUpperCase() || "FILE", bg: "#64748B" };
}

export function TransferView({ snap, initialPeerId, toastText }: Props) {
  const peers = useMemo(
    () => snap.nodes.filter((n) => n.nodeId !== "__shared__"),
    [snap.nodes]
  );
  const [selectedPeerId, setSelectedPeerId] = useState<string>("");
  const [inputText, setInputText] = useState("");
  const [dragging, setDragging] = useState(false);
  const [localNotice, setLocalNotice] = useState<string | null>(null);
  const listEndRef = useRef<HTMLDivElement | null>(null);

  const flashNotice = (msg: string) => {
    setLocalNotice(msg);
    window.setTimeout(() => {
      setLocalNotice((prev) => (prev === msg ? null : prev));
    }, 3200);
  };

  useEffect(() => {
    if (initialPeerId && peers.some((p) => p.nodeId === initialPeerId)) {
      setSelectedPeerId(initialPeerId);
      return;
    }
    if (!selectedPeerId && peers.length > 0) {
      setSelectedPeerId(peers[0].nodeId);
    }
  }, [initialPeerId, peers, selectedPeerId]);

  const activePeer = peers.find((p) => p.nodeId === selectedPeerId) || null;
  const messages: TransferChatMessage[] = selectedPeerId
    ? snap.transferSessions?.[selectedPeerId] ?? []
    : [];
  const peerState = selectedPeerId ? snap.peerStates?.[selectedPeerId] : undefined;
  const isConnected = Boolean(peerState?.connected);

  useEffect(() => {
    if (!selectedPeerId) return;
    if ((snap.transferUnread?.[selectedPeerId] ?? 0) > 0) {
      invoke("transfer_mark_read", { peerNodeId: selectedPeerId }).catch(() => {});
    }
  }, [selectedPeerId, snap.transferUnread]);

  useEffect(() => {
    listEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages.length, selectedPeerId]);

  const handleSelectPeer = (peerId: string) => {
    setSelectedPeerId(peerId);
    invoke("transfer_mark_read", { peerNodeId: peerId }).catch(() => {});
    const st = snap.peerStates?.[peerId];
    if (!st || !st.connected) {
      invoke("transfer_connect_peer", { peerNodeId: peerId }).catch(() => {});
    }
  };

  const handleSendText = () => {
    const t = inputText.trim();
    if (!t || !selectedPeerId) return;
    if (!isConnected) {
      flashNotice("请先与目标设备建立连接后再发送");
      return;
    }
    setInputText("");
    invoke("transfer_send_text", { peerNodeId: selectedPeerId, text: t }).catch(() => {});
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    if (!selectedPeerId) return;
    const items = e.clipboardData?.items;
    if (!items) return;
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (item.type.startsWith("image/")) {
        e.preventDefault();
        if (!isConnected) {
          flashNotice("请先与目标设备建立连接后再粘贴图片");
          return;
        }
        const file = item.getAsFile();
        if (!file) return;
        const reader = new FileReader();
        reader.onload = () => {
          if (typeof reader.result === "string") {
            invoke("transfer_send_clipboard_image", {
              peerNodeId: selectedPeerId,
              dataUrl: reader.result,
            }).catch(() => {});
          }
        };
        reader.readAsDataURL(file);
        return;
      }
    }
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setDragging(false);
    if (!selectedPeerId) return;
    if (!isConnected) {
      flashNotice("请先与目标设备建立连接后再拖拽发送文件");
      return;
    }
    const files = e.dataTransfer?.files;
    if (!files || files.length === 0) return;
    for (let i = 0; i < files.length; i++) {
      const f = files[i];
      if (f.size > 256 * 1024 * 1024) {
        flashNotice(`单个文件不能超过 256 MB：${f.name}`);
        continue;
      }
      if (f.size <= 32 * 1024 * 1024) {
        const reader = new FileReader();
        reader.onload = () => {
          if (typeof reader.result === "string") {
            invoke("transfer_send_dropped_file", {
              peerNodeId: selectedPeerId,
              fileName: f.name,
              dataUrl: reader.result,
            }).catch(() => {});
          }
        };
        reader.readAsDataURL(f);
      } else {
        flashNotice("拖拽快传上限 32 MB，大文件（最大 256 MB）请点击左下角「选文件 / 图片」流式发送");
      }
    }
  };

  return (
    <div
      className="h-screen w-screen flex bg-[#F5F5F5] dark:bg-[#191B20] text-[#111827] dark:text-[#F3F4F6] select-none overflow-hidden relative"
      onDragOver={(e) => {
        e.preventDefault();
        if (selectedPeerId) setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={handleDrop}
    >
      {(localNotice || toastText) && (
        <div className="fixed top-3 left-1/2 -translate-x-1/2 z-50 px-3.5 py-1.5 rounded-full bg-[#111827]/90 text-white text-[12px] shadow-lg">
          {localNotice || toastText}
        </div>
      )}

      {dragging && activePeer && (
        <div className="absolute inset-0 z-40 bg-[#07C160]/15 backdrop-blur-[1px] border-2 border-dashed border-[#07C160] flex items-center justify-center pointer-events-none">
          <div className="px-5 py-3 rounded-xl bg-white dark:bg-[#232730] shadow-lg text-[14px] font-medium text-[#07C160]">
            松开鼠标立即发送给 {activePeer.label}
          </div>
        </div>
      )}

      {/* 左栏：微信风设备列表 */}
      <aside className="w-[228px] shrink-0 bg-[#ECECEC] dark:bg-[#1F2229] border-r border-[#E0E0E0] dark:border-[#2C303A] flex flex-col">
        <div className="px-3.5 py-3 flex items-center justify-between border-b border-[#E0E0E0] dark:border-[#2C303A]">
          <div className="flex items-center gap-2 min-w-0">
            <div className="w-7 h-7 rounded-lg bg-[#07C160] text-white flex items-center justify-center shrink-0">
              <Send className="w-3.5 h-3.5" />
            </div>
            <div className="min-w-0">
              <div className="text-[13px] font-semibold truncate">文件传输助手</div>
              <div className="text-[10.5px] text-[#6B7280] dark:text-[#9CA3AF] truncate">
                {snap.directReady ? "直连服务已就绪" : "等待网络"}
              </div>
            </div>
          </div>
          <button
            title="刷新设备列表"
            onClick={() => invoke("refresh_nodes")}
            className="p-1.5 rounded-md hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto py-1.5">
          {peers.length === 0 ? (
            <div className="px-4 py-8 text-center text-[12px] text-[#6B7280] space-y-2">
              <div>暂未发现其他设备</div>
              <div className="text-[11px] text-[#9CA3AF]">
                在手机或其他电脑配置同一 WebDAV 后自动出现
              </div>
            </div>
          ) : (
            peers.map((peer) => {
              const active = peer.nodeId === selectedPeerId;
              const st = snap.peerStates?.[peer.nodeId];
              const unread = snap.transferUnread?.[peer.nodeId] ?? 0;
              const list = snap.transferSessions?.[peer.nodeId] ?? [];
              const last = list[list.length - 1];
              const isPhone = peer.label.toLowerCase().includes("android") || peer.label.includes("手机");
              const preview = last
                ? last.kind === "text" || last.kind === "system"
                  ? last.text
                  : last.kind === "image"
                    ? `[图片] ${last.fileName}`
                    : `[文件] ${last.fileName}`
                : peer.online
                  ? "在线 · 点击建立连接"
                  : "离线";
              return (
                <button
                  key={peer.nodeId}
                  onClick={() => handleSelectPeer(peer.nodeId)}
                  className={`w-full px-3 py-2.5 flex items-center gap-2.5 text-left transition-colors ${
                    active
                      ? "bg-[#D9D9D9] dark:bg-[#2D323E]"
                      : "hover:bg-black/5 dark:hover:bg-white/5"
                  }`}
                >
                  <div className="relative w-9 h-9 rounded-lg bg-white dark:bg-[#2B303B] border border-[#E5E7EB] dark:border-[#373D4B] flex items-center justify-center shrink-0 text-[#2563EB]">
                    {isPhone ? (
                      <Smartphone className="w-4 h-4" />
                    ) : (
                      <Laptop className="w-4 h-4" />
                    )}
                    <span
                      className={`absolute -bottom-0.5 -right-0.5 w-2.5 h-2.5 rounded-full border-2 border-[#ECECEC] dark:border-[#1F2229] ${
                        st?.connected
                          ? "bg-[#07C160]"
                          : peer.online
                            ? "bg-[#3B82F6]"
                            : "bg-[#9CA3AF]"
                      }`}
                    />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center justify-between gap-1">
                      <span className="text-[13px] font-medium truncate">{peer.label}</span>
                      {unread > 0 && (
                        <span className="px-1.5 py-0.2 rounded-full bg-[#EF4444] text-white text-[10px] font-semibold">
                          {unread}
                        </span>
                      )}
                    </div>
                    <div className="text-[11px] text-[#6B7280] dark:text-[#9CA3AF] truncate mt-0.5">
                      {preview}
                    </div>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* 右栏：微信风格 1 对 1 会话流 */}
      <section className="flex-1 flex flex-col min-w-0 bg-[#F5F5F5] dark:bg-[#191B20]">
        {!activePeer ? (
          <div className="flex-1 flex items-center justify-center text-[#9CA3AF] text-[13px]">
            请先在左侧选择目标设备建立直连
          </div>
        ) : (
          <>
            {/* 顶栏 */}
            <header className="px-5 py-3 bg-[#F5F5F5] dark:bg-[#191B20] border-b border-[#E5E5E5] dark:border-[#2A2E38] flex items-center justify-between gap-3">
              <div className="flex items-center gap-2.5 min-w-0">
                <h2 className="text-[15px] font-semibold truncate">{activePeer.label}</h2>
                <span
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium ${
                    peerState?.connected && peerState.transport === "direct"
                      ? "bg-[#07C160]/15 text-[#07C160]"
                      : peerState?.connected && (peerState.transport === "relay" || peerState.transport === "webdav")
                        ? "bg-amber-500/15 text-amber-600 dark:text-amber-400"
                        : "bg-black/5 dark:bg-white/10 text-[#6B7280]"
                  }`}
                >
                  <Wifi className="w-3 h-3" />
                  {peerState?.connected && peerState.transport === "direct"
                    ? "已直连"
                    : peerState?.connected && (peerState.transport === "relay" || peerState.transport === "webdav")
                      ? "已连接 · 实时中转"
                      : "未连接"}
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  onClick={() => invoke("transfer_connect_peer", { peerNodeId: activePeer.nodeId })}
                  className="px-2.5 py-1 rounded-md text-[12px] bg-white dark:bg-[#242832] border border-[#E5E7EB] dark:border-[#343946] hover:bg-[#F9FAFB] dark:hover:bg-[#2C313D] inline-flex items-center gap-1"
                >
                  <Link2 className="w-3.5 h-3.5" /> {isConnected ? "重新连接" : "建立连接"}
                </button>
                <button
                  onClick={() => invoke("open_downloads")}
                  title="打开接收目录"
                  className="p-1.5 rounded-md hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
                >
                  <FolderOpen className="w-4 h-4" />
                </button>
                <button
                  onClick={() => invoke("transfer_clear_session", { peerNodeId: activePeer.nodeId })}
                  title="清空当前会话"
                  className="p-1.5 rounded-md hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
                >
                  <Trash2 className="w-4 h-4" />
                </button>
              </div>
            </header>

            {/* 消息时间线 */}
            <div className="flex-1 overflow-y-auto px-5 py-4 space-y-3 select-text">
              {messages.length === 0 ? (
                <div className="py-16 text-center text-[12.5px] text-[#9CA3AF]">
                  点击「重新直连」或直接发文字、贴图、拖拽文件开始传输
                </div>
              ) : (
                messages.map((m) => {
                  if (m.direction === "system" || m.kind === "system") {
                    return (
                      <div key={m.id} className="flex justify-center">
                        <span className="px-3 py-1 rounded-full bg-black/5 dark:bg-white/10 text-[11px] text-[#6B7280] dark:text-[#9CA3AF]">
                          {m.text} · {fmtTime(m.timestampMs)}
                        </span>
                      </div>
                    );
                  }
                  const isOut = m.direction === "out";
                  const badge = extBadge(m.fileName);
                  return (
                    <div
                      key={m.id}
                      className={`flex flex-col ${isOut ? "items-end" : "items-start"}`}
                    >
                      <div className="text-[10.5px] text-[#9CA3AF] mb-1 px-1">
                        {isOut ? "本机" : m.senderName} · {fmtTime(m.timestampMs)} ·{" "}
                        {m.transport === "direct" ? "直连" : "中转"}
                        {m.status === "sending" ? " · 发送中…" : m.status === "failed" ? " · 失败" : ""}
                      </div>

                      {m.kind === "text" && (
                        <div className="group relative max-w-[75%]">
                          <div
                            onClick={() => invoke("transfer_copy_text", { text: m.text })}
                            title="点击复制"
                            className={`px-3.5 py-2 rounded-xl text-[13.5px] leading-relaxed whitespace-pre-wrap break-words cursor-pointer shadow-xs ${
                              isOut
                                ? "bg-[#95EC69] dark:bg-[#2B6B3A] text-[#111827] dark:text-[#F3F4F6]"
                                : "bg-white dark:bg-[#262A34] text-[#111827] dark:text-[#F3F4F6]"
                            }`}
                          >
                            {m.text}
                          </div>
                          <div className="hidden group-hover:flex gap-1 mt-1 justify-end">
                            <button
                              onClick={() => invoke("transfer_copy_text", { text: m.text })}
                              className="p-1 rounded bg-white/90 dark:bg-[#262A34] text-[#6B7280] hover:text-[#111827]"
                              title="复制"
                            >
                              <Copy className="w-3 h-3" />
                            </button>
                            <button
                              onClick={() =>
                                invoke("transfer_delete_message", {
                                  peerNodeId: activePeer.nodeId,
                                  msgId: m.id,
                                })
                              }
                              className="p-1 rounded bg-white/90 dark:bg-[#262A34] text-[#6B7280] hover:text-red-500"
                              title="删除"
                            >
                              <Trash2 className="w-3 h-3" />
                            </button>
                          </div>
                        </div>
                      )}

                      {m.kind === "image" && (
                        <div className="group max-w-[260px] rounded-xl overflow-hidden bg-white dark:bg-[#262A34] border border-[#E5E7EB] dark:border-[#343946] shadow-xs">
                          {m.previewDataUrl ? (
                            <img
                              src={m.previewDataUrl}
                              alt={m.fileName}
                              onClick={() => invoke("transfer_open_file", { path: m.localPath })}
                              className="max-h-[220px] w-auto object-contain cursor-pointer"
                            />
                          ) : (
                            <div
                              onClick={() => invoke("transfer_open_file", { path: m.localPath })}
                              className="px-4 py-6 flex items-center gap-2 text-[12.5px] text-[#6B7280] cursor-pointer"
                            >
                              <ImageIcon className="w-4 h-4" />
                              <span className="truncate">{m.fileName}</span>
                            </div>
                          )}
                          <div className="px-2.5 py-1.5 flex items-center justify-between text-[11px] text-[#6B7280] border-t border-[#F1F5F9] dark:border-[#303542]">
                            <span className="truncate">{m.fileSizeText}</span>
                            <div className="flex gap-2 shrink-0">
                              <button
                                onClick={() => invoke("transfer_reveal_file", { path: m.localPath })}
                                className="hover:text-[#2563EB]"
                              >
                                目录
                              </button>
                              <button
                                onClick={() =>
                                  invoke("transfer_delete_message", {
                                    peerNodeId: activePeer.nodeId,
                                    msgId: m.id,
                                  })
                                }
                                className="hover:text-red-500"
                              >
                                删除
                              </button>
                            </div>
                          </div>
                        </div>
                      )}

                      {m.kind === "file" && (
                        <div className="w-[270px] rounded-xl bg-white dark:bg-[#262A34] border border-[#E5E7EB] dark:border-[#343946] p-3 shadow-xs">
                          <div
                            onClick={() => invoke("transfer_open_file", { path: m.localPath })}
                            className="flex items-start justify-between gap-2.5 cursor-pointer"
                          >
                            <div className="min-w-0 flex-1">
                              <div className="text-[13px] font-medium line-clamp-2 break-all">
                                {m.fileName}
                              </div>
                              <div className="text-[11px] text-[#6B7280] mt-1">
                                {m.fileSizeText}
                              </div>
                            </div>
                            <div
                              className="w-10 h-10 rounded-lg text-white text-[10px] font-bold flex items-center justify-center shrink-0"
                              style={{ backgroundColor: badge.bg }}
                            >
                              {badge.label}
                            </div>
                          </div>
                          <div className="mt-2 pt-2 border-t border-[#F1F5F9] dark:border-[#303542] flex items-center justify-between text-[11px] text-[#6B7280]">
                            <span className="inline-flex items-center gap-1">
                              <FileText className="w-3 h-3" />
                              {isOut ? "已发送" : "已接收"}
                            </span>
                            <div className="flex gap-2.5">
                              <button
                                onClick={() => invoke("transfer_open_file", { path: m.localPath })}
                                className="text-[#2563EB] hover:underline"
                              >
                                打开
                              </button>
                              <button
                                onClick={() => invoke("transfer_reveal_file", { path: m.localPath })}
                                className="hover:text-[#111827] dark:hover:text-white"
                              >
                                文件夹
                              </button>
                              <button
                                onClick={() =>
                                  invoke("transfer_delete_message", {
                                    peerNodeId: activePeer.nodeId,
                                    msgId: m.id,
                                  })
                                }
                                className="hover:text-red-500"
                              >
                                删除
                              </button>
                            </div>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })
              )}
              <div ref={listEndRef} />
            </div>

            {/* 待发送队列条（由右键「发送到」带入） */}
            {snap.queuedFiles.length > 0 && (
              <div className="px-4 py-2 bg-[#ECFDF5] dark:bg-[#193024] border-t border-[#A7F3D0] dark:border-[#244A36] flex items-center justify-between gap-2 text-[12px]">
                <span className="truncate">
                  待发送队列（{snap.queuedFiles.length} 个）：{snap.queuedFiles.join("，")}
                </span>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    disabled={!isConnected}
                    onClick={() =>
                      invoke("transfer_send_files", { peerNodeId: activePeer.nodeId })
                    }
                    className="px-2.5 py-1 rounded bg-[#07C160] disabled:opacity-40 text-white text-[11.5px] font-medium"
                  >
                    立即发送
                  </button>
                  <button
                    onClick={() => invoke("transfer_clear_queued")}
                    className="p-1 text-[#6B7280] hover:text-[#111827]"
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            )}

            {/* 未连接门控提示条 */}
            {!isConnected && (
              <div className="px-4 py-2.5 bg-amber-50 dark:bg-amber-950/30 border-t border-amber-200/80 dark:border-amber-800/40 flex items-center justify-between gap-3 text-[12px]">
                <span className="text-amber-800 dark:text-amber-200 truncate">
                  请先与 {activePeer.label} 建立连接后再发送（优先直连，无法直连时自动走中转保底）
                </span>
                <button
                  onClick={() => invoke("transfer_connect_peer", { peerNodeId: activePeer.nodeId })}
                  className="px-3 py-1 rounded-md bg-[#07C160] hover:bg-[#06AD56] text-white text-[12px] font-medium shrink-0"
                >
                  建立连接
                </button>
              </div>
            )}

            {/* 底部微信式输入发送栏 */}
            <footer className="bg-white dark:bg-[#1E2128] border-t border-[#E5E5E5] dark:border-[#2A2E38] px-4 py-2.5 flex flex-col gap-2">
              <div className="flex items-center gap-2 text-[#6B7280]">
                <button
                  disabled={!isConnected}
                  onClick={() =>
                    invoke("transfer_pick_files", { peerNodeId: activePeer.nodeId })
                  }
                  className="px-2 py-1 rounded hover:bg-black/5 dark:hover:bg-white/10 disabled:opacity-40 inline-flex items-center gap-1 text-[12px]"
                  title="选择文件或图片发送（单文件最大 256 MB）"
                >
                  <Paperclip className="w-3.5 h-3.5" /> 选文件 / 图片
                </button>
                <span className="text-[11px] text-[#9CA3AF]">
                  单文件最大 256 MB · 支持 Ctrl+V 贴图 · 拖拽快传 ≤32 MB
                </span>
              </div>
              <div className="flex items-end gap-2">
                <textarea
                  disabled={!isConnected}
                  value={inputText}
                  onChange={(e) => setInputText(e.target.value)}
                  onPaste={handlePaste}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey) {
                      e.preventDefault();
                      handleSendText();
                    }
                  }}
                  rows={2}
                  placeholder={
                    isConnected
                      ? `发消息给 ${activePeer.label}（Enter 发送，Shift+Enter 换行）`
                      : "请先点击上方「建立连接」后再输入或发送文件"
                  }
                  className="flex-1 resize-none rounded-lg bg-[#F5F5F5] dark:bg-[#262A34] px-3 py-2 text-[13px] outline-none focus:ring-1 focus:ring-[#07C160] disabled:opacity-50"
                />
                <button
                  onClick={handleSendText}
                  disabled={!isConnected || !inputText.trim()}
                  className="px-4 py-2 rounded-lg bg-[#07C160] hover:bg-[#06AD56] disabled:opacity-40 text-white text-[13px] font-medium shrink-0"
                >
                  发送
                </button>
              </div>
            </footer>
          </>
        )}
      </section>
    </div>
  );
}
