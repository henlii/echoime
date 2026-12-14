// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors

import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Copy,
  FolderOpen,
  Image as ImageIcon,
  Laptop,
  Paperclip,
  RefreshCw,
  Send,
  Smartphone,
  Trash2,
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

function baseName(p: string): string {
  const parts = p.split(/[\\/]/);
  return parts[parts.length - 1] || p;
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
  const [connectingPeerId, setConnectingPeerId] = useState<string | null>(null);
  const listEndRef = useRef<HTMLDivElement | null>(null);
  const autoConnectRef = useRef<string>("");
  const appliedInitialPeerRef = useRef<string | null>(null);
  const connectTimerRef = useRef<number | null>(null);

  const flashNotice = (msg: string) => {
    setLocalNotice(msg);
    window.setTimeout(() => {
      setLocalNotice((prev) => (prev === msg ? null : prev));
    }, 2800);
  };

  const safeInvoke = (cmd: string, args?: Record<string, unknown>) =>
    invoke(cmd, args).catch((err) => {
      const msg = err instanceof Error ? err.message : String(err || "操作失败");
      flashNotice(msg);
    });

  const triggerConnect = (peerId: string) => {
    setConnectingPeerId(peerId);
    if (connectTimerRef.current !== null) {
      window.clearTimeout(connectTimerRef.current);
    }
    connectTimerRef.current = window.setTimeout(() => {
      setConnectingPeerId((prev) => (prev === peerId ? null : prev));
    }, 4000);
    invoke("transfer_connect_peer", { peerNodeId: peerId }).catch((err) => {
      setConnectingPeerId((prev) => (prev === peerId ? null : prev));
      const msg = err instanceof Error ? err.message : String(err || "连接失败");
      flashNotice(msg);
    });
  };

  useEffect(() => {
    return () => {
      if (connectTimerRef.current !== null) {
        window.clearTimeout(connectTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (
      initialPeerId &&
      appliedInitialPeerRef.current !== initialPeerId &&
      peers.some((p) => p.nodeId === initialPeerId)
    ) {
      appliedInitialPeerRef.current = initialPeerId;
      setSelectedPeerId(initialPeerId);
      return;
    }
    if (peers.length > 0 && (!selectedPeerId || !peers.some((p) => p.nodeId === selectedPeerId))) {
      setSelectedPeerId(peers[0].nodeId);
    }
  }, [initialPeerId, peers, selectedPeerId]);

  const activePeer = peers.find((p) => p.nodeId === selectedPeerId) || null;
  const messages: TransferChatMessage[] = selectedPeerId
    ? snap.transferSessions?.[selectedPeerId] ?? []
    : [];
  const peerState = selectedPeerId ? snap.peerStates?.[selectedPeerId] : undefined;
  const isConnected = Boolean(peerState?.connected);
  const isConnecting = !isConnected && Boolean(selectedPeerId) && connectingPeerId === selectedPeerId;

  // 选中设备或带待发送文件打开时自动发起一次连接；连上后重置标记，断线可再自动连
  useEffect(() => {
    if (!selectedPeerId) return;
    if (isConnected) {
      autoConnectRef.current = "";
      setConnectingPeerId((prev) => (prev === selectedPeerId ? null : prev));
      return;
    }
    const key = `${selectedPeerId}:${snap.queuedFiles.length > 0 ? "q" : "n"}`;
    if (autoConnectRef.current === key) return;
    autoConnectRef.current = key;
    triggerConnect(selectedPeerId);
  }, [selectedPeerId, isConnected, snap.queuedFiles.length]);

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
  };

  const handleSendText = () => {
    const t = inputText.trim();
    if (!t || !selectedPeerId) return;
    if (!isConnected) {
      flashNotice("未连接设备，正在重试连接");
      triggerConnect(selectedPeerId);
      return;
    }
    invoke("transfer_send_text", { peerNodeId: selectedPeerId, text: t })
      .then(() => {
        setInputText("");
      })
      .catch((err) => {
        const msg = err instanceof Error ? err.message : String(err || "发送失败");
        flashNotice(msg);
      });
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
          flashNotice("未连接设备，正在重试连接");
          triggerConnect(selectedPeerId);
          return;
        }
        const file = item.getAsFile();
        if (!file) return;
        const reader = new FileReader();
        reader.onload = () => {
          if (typeof reader.result === "string") {
            safeInvoke("transfer_send_clipboard_image", {
              peerNodeId: selectedPeerId,
              dataUrl: reader.result,
            });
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
      flashNotice("未连接设备，请连接后再拖入");
      triggerConnect(selectedPeerId);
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
            safeInvoke("transfer_send_dropped_file", {
              peerNodeId: selectedPeerId,
              fileName: f.name,
              dataUrl: reader.result,
            });
          }
        };
        reader.readAsDataURL(f);
      } else {
        flashNotice("大于 32 MB 的文件请点击左下角回形针选择发送");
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
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          setDragging(false);
        }
      }}
      onDrop={handleDrop}
    >
      {(localNotice || toastText) && (
        <div className="fixed top-3 left-1/2 -translate-x-1/2 z-50 px-3 py-1 rounded-full bg-[#111827]/88 text-white text-[12px] shadow-md">
          {localNotice || toastText}
        </div>
      )}

      {dragging && activePeer && (
        <div className="absolute inset-0 z-40 bg-[#07C160]/12 border-2 border-dashed border-[#07C160] flex items-center justify-center pointer-events-none">
          <div className="px-4 py-2.5 rounded-xl bg-white dark:bg-[#232730] shadow text-[13.5px] font-medium text-[#07C160]">
            松开发送给 {activePeer.label}
          </div>
        </div>
      )}

      {/* 极简左侧设备栏 */}
      <aside className="w-[186px] shrink-0 bg-[#EFEFEF] dark:bg-[#1E2128] border-r border-[#E2E2E2] dark:border-[#2B2F39] flex flex-col">
        <div className="h-11 px-3 flex items-center justify-between border-b border-[#E2E2E2] dark:border-[#2B2F39]">
          <div className="flex items-center gap-1.5 min-w-0">
            <span
              className={`w-2 h-2 rounded-full shrink-0 ${
                snap.directReady ? "bg-[#07C160]" : "bg-[#9CA3AF]"
              }`}
              title={snap.directReady ? "传输服务已就绪" : "等待网络"}
            />
            <span className="text-[13px] font-semibold truncate">设备</span>
          </div>
          <button
            title="刷新设备"
            onClick={() => safeInvoke("refresh_nodes")}
            className="p-1 rounded hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto py-1">
          {peers.length === 0 ? (
            <div className="px-3 py-10 text-center text-[12px] text-[#9CA3AF]">
              暂无在线设备
            </div>
          ) : (
            peers.map((peer) => {
              const active = peer.nodeId === selectedPeerId;
              const st = snap.peerStates?.[peer.nodeId];
              const unread = snap.transferUnread?.[peer.nodeId] ?? 0;
              const isPhone =
                peer.label.toLowerCase().includes("android") || peer.label.includes("手机");
              return (
                <button
                  key={peer.nodeId}
                  onClick={() => handleSelectPeer(peer.nodeId)}
                  className={`w-full px-3 py-2 flex items-center gap-2 text-left transition-colors ${
                    active
                      ? "bg-[#DFDFDF] dark:bg-[#2C313C]"
                      : "hover:bg-black/5 dark:hover:bg-white/5"
                  }`}
                >
                  <div className="relative w-7 h-7 rounded-lg bg-white dark:bg-[#2A2F3A] flex items-center justify-center shrink-0 text-[#4B5563] dark:text-[#CBD5E1]">
                    {isPhone ? (
                      <Smartphone className="w-3.5 h-3.5" />
                    ) : (
                      <Laptop className="w-3.5 h-3.5" />
                    )}
                    <span
                      className={`absolute -bottom-0.5 -right-0.5 w-2 h-2 rounded-full border border-[#EFEFEF] dark:border-[#1E2128] ${
                        st?.connected
                          ? "bg-[#07C160]"
                          : peer.online
                            ? "bg-[#3B82F6]"
                            : "bg-[#9CA3AF]"
                      }`}
                    />
                  </div>
                  <span className="text-[13px] font-medium truncate flex-1">{peer.label}</span>
                  {unread > 0 && (
                    <span className="px-1.5 rounded-full bg-[#EF4444] text-white text-[10px] font-semibold">
                      {unread}
                    </span>
                  )}
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* 右侧极简聊天传输区 */}
      <section className="flex-1 flex flex-col min-w-0">
        {!activePeer ? (
          <div className="flex-1 flex items-center justify-center px-6 text-center text-[#9CA3AF] text-[13px]">
            {peers.length === 0
              ? "暂无在线设备，请先在另一台设备打开回响输入法"
              : "在左侧选择设备开始传输"}
          </div>
        ) : (
          <>
            <header className="h-11 px-4 border-b border-[#E5E5E5] dark:border-[#2A2E38] flex items-center justify-between gap-2 shrink-0">
              <div className="flex items-center gap-2 min-w-0">
                <h2 className="text-[14px] font-semibold truncate">{activePeer.label}</h2>
                <button
                  type="button"
                  onClick={() => triggerConnect(activePeer.nodeId)}
                  title={isConnected ? "点击重新连接" : "点击建立连接"}
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] transition-colors ${
                    peerState?.connected && peerState.transport === "direct"
                      ? "bg-[#07C160]/12 text-[#07C160]"
                      : peerState?.connected
                        ? "bg-amber-500/12 text-amber-600 dark:text-amber-400"
                        : "bg-black/6 dark:bg-white/10 text-[#6B7280] hover:bg-[#07C160]/15 hover:text-[#07C160]"
                  }`}
                >
                  <span
                    className={`w-1.5 h-1.5 rounded-full ${
                      peerState?.connected && peerState.transport === "direct"
                        ? "bg-[#07C160]"
                        : peerState?.connected
                          ? "bg-amber-500"
                          : "bg-[#9CA3AF]"
                    }`}
                  />
                  {peerState?.connected && peerState.transport === "direct"
                    ? "直连"
                    : peerState?.connected
                      ? "中转"
                      : isConnecting
                        ? "连接中…"
                        : "连接"}
                </button>
              </div>
              <div className="flex items-center gap-1 shrink-0">
                <button
                  onClick={() => safeInvoke("open_downloads")}
                  title="打开接收目录"
                  className="p-1.5 rounded hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
                >
                  <FolderOpen className="w-4 h-4" />
                </button>
                <button
                  onClick={() =>
                    safeInvoke("transfer_clear_session", { peerNodeId: activePeer.nodeId })
                  }
                  title="清空会话"
                  className="p-1.5 rounded hover:bg-black/5 dark:hover:bg-white/10 text-[#6B7280]"
                >
                  <Trash2 className="w-4 h-4" />
                </button>
              </div>
            </header>

            <div className="flex-1 overflow-y-auto px-4 py-3 space-y-2.5 select-text">
              {messages.length === 0 ? (
                <div className="py-16 text-center text-[12.5px] text-[#9CA3AF]">
                  发送文字、粘贴图片或拖入文件
                </div>
              ) : (
                messages.map((m) => {
                  if (m.direction === "system" || m.kind === "system") {
                    return (
                      <div key={m.id} className="flex justify-center">
                        <span className="px-2.5 py-0.5 rounded-full bg-black/5 dark:bg-white/8 text-[11px] text-[#9CA3AF]">
                          {m.text}
                        </span>
                      </div>
                    );
                  }
                  const isOut = m.direction === "out";
                  const badge = extBadge(m.fileName);
                  return (
                    <div
                      key={m.id}
                      className={`group flex flex-col ${isOut ? "items-end" : "items-start"}`}
                    >
                      {m.kind === "text" && (
                        <div
                          onClick={() => safeInvoke("transfer_copy_text", { text: m.text })}
                          title="点击复制"
                          className={`max-w-[78%] px-3 py-2 rounded-xl text-[13px] leading-relaxed whitespace-pre-wrap break-words cursor-pointer ${
                            isOut
                              ? "bg-[#95EC69] dark:bg-[#2B6B3A] text-[#111827] dark:text-[#F3F4F6]"
                              : "bg-white dark:bg-[#262A34] text-[#111827] dark:text-[#F3F4F6]"
                          }`}
                        >
                          {m.text}
                        </div>
                      )}

                      {m.kind === "image" && (
                        <div className="max-w-[230px] rounded-xl overflow-hidden bg-white dark:bg-[#262A34] border border-[#E5E7EB] dark:border-[#343946]">
                          {m.previewDataUrl ? (
                            <img
                              src={m.previewDataUrl}
                              alt={m.fileName}
                              onClick={() =>
                                safeInvoke("transfer_open_file", { path: m.localPath })
                              }
                              className="max-h-[190px] w-auto object-contain cursor-pointer"
                            />
                          ) : (
                            <div
                              onClick={() =>
                                safeInvoke("transfer_open_file", { path: m.localPath })
                              }
                              className="px-3 py-4 flex items-center gap-2 text-[12px] text-[#6B7280] cursor-pointer"
                            >
                              <ImageIcon className="w-4 h-4 shrink-0" />
                              <span className="truncate">{m.fileName}</span>
                            </div>
                          )}
                        </div>
                      )}

                      {m.kind === "file" && (
                        <div
                          onClick={() => safeInvoke("transfer_open_file", { path: m.localPath })}
                          className="w-[240px] rounded-xl bg-white dark:bg-[#262A34] border border-[#E5E7EB] dark:border-[#343946] px-3 py-2.5 flex items-center gap-2.5 cursor-pointer hover:border-[#07C160]/60 transition-colors"
                        >
                          <div
                            className="w-9 h-9 rounded-lg text-white text-[10px] font-bold flex items-center justify-center shrink-0"
                            style={{ backgroundColor: badge.bg }}
                          >
                            {badge.label}
                          </div>
                          <div className="min-w-0 flex-1">
                            <div className="text-[12.5px] font-medium truncate">{m.fileName}</div>
                            <div className="text-[11px] text-[#9CA3AF] mt-0.5">{m.fileSizeText}</div>
                          </div>
                        </div>
                      )}

                      <div className="flex items-center gap-2 mt-0.5 px-1 text-[10.5px] text-[#9CA3AF]">
                        <span>{fmtTime(m.timestampMs)}</span>
                        {m.status === "sending" && <span>发送中…</span>}
                        {m.status === "failed" && <span className="text-red-500">失败</span>}
                        <span className="hidden group-hover:inline-flex items-center gap-1.5">
                          {m.kind === "text" && (
                            <button
                              onClick={() => safeInvoke("transfer_copy_text", { text: m.text })}
                              className="hover:text-[#111827] dark:hover:text-white"
                              title="复制"
                            >
                              <Copy className="w-3 h-3" />
                            </button>
                          )}
                          {(m.kind === "file" || m.kind === "image") && (
                            <button
                              onClick={() =>
                                safeInvoke("transfer_reveal_file", { path: m.localPath })
                              }
                              className="hover:text-[#2563EB]"
                            >
                              目录
                            </button>
                          )}
                          <button
                            onClick={() =>
                              safeInvoke("transfer_delete_message", {
                                peerNodeId: activePeer.nodeId,
                                msgId: m.id,
                              })
                            }
                            className="hover:text-red-500"
                            title="删除"
                          >
                            删除
                          </button>
                        </span>
                      </div>
                    </div>
                  );
                })
              )}
              <div ref={listEndRef} />
            </div>
          </>
        )}

        {/* 待发送文件条（由资源管理器右键「使用回响输入法传输」带入；无在线设备时也可见可清空） */}
        {snap.queuedFiles.length > 0 && (
          <div className="px-3.5 py-2 bg-[#ECFDF5] dark:bg-[#193024] border-t border-[#A7F3D0] dark:border-[#244A36] flex items-center justify-between gap-2 text-[12px]">
            <span className="truncate">
              待发 {snap.queuedFiles.length} 个：
              {snap.queuedFiles.map(baseName).join("、")}
            </span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                disabled={!activePeer || !isConnected}
                onClick={() => {
                  if (!activePeer) return;
                  safeInvoke("transfer_send_files", { peerNodeId: activePeer.nodeId });
                }}
                className="px-2.5 py-1 rounded-md bg-[#07C160] hover:bg-[#06AD56] disabled:opacity-40 text-white text-[11.5px] font-medium"
              >
                {activePeer ? `发送给 ${activePeer.label}` : "等待设备在线"}
              </button>
              <button
                onClick={() => safeInvoke("transfer_clear_queued")}
                title="清空待发"
                className="p-1 text-[#6B7280] hover:text-[#111827] dark:hover:text-white"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>
        )}

        {/* 底部极简输入栏 */}
        {activePeer && (
          <footer className="bg-white dark:bg-[#1E2128] border-t border-[#E5E5E5] dark:border-[#2A2E38] px-3 py-2 flex items-end gap-2">
            <button
              disabled={!isConnected}
              onClick={() => safeInvoke("transfer_pick_files", { peerNodeId: activePeer.nodeId })}
              className="p-2 rounded-lg hover:bg-black/5 dark:hover:bg-white/10 disabled:opacity-40 text-[#6B7280] shrink-0"
              title="选择文件或图片发送"
            >
              <Paperclip className="w-4 h-4" />
            </button>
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
              rows={1}
              placeholder={
                isConnected
                  ? "输入文字，支持粘贴图片或拖入文件"
                  : isConnecting
                    ? "正在连接设备…"
                    : "未连接，点上方「连接」重试"
              }
              className="flex-1 resize-none rounded-lg bg-[#F5F5F5] dark:bg-[#262A34] px-3 py-2 text-[13px] max-h-24 outline-none focus:ring-1 focus:ring-[#07C160] disabled:opacity-50"
            />
            <button
              onClick={handleSendText}
              disabled={!isConnected || !inputText.trim()}
              title="发送"
              className="px-3.5 py-2 rounded-lg bg-[#07C160] hover:bg-[#06AD56] disabled:opacity-40 text-white text-[13px] font-medium inline-flex items-center gap-1 shrink-0"
            >
              <Send className="w-3.5 h-3.5" />
              发送
            </button>
          </footer>
        )}
      </section>
    </div>
  );
}
