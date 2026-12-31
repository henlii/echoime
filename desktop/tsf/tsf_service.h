/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * Windows TSF 文本服务核心（参考 rime/weasel WeaselTSF，GPL-3.0）。
 */
#pragma once

#include "com_ptr.h"
#include "echoime_guids.h"
#include "ipc_client.h"
#include "tsf_mingw_compat.h"
#include <string>

class EchoLangBarButton;

class EchoImeTsf : public ITfTextInputProcessorEx,
                   public ITfThreadMgrEventSink,
                   public ITfTextEditSink,
                   public ITfTextLayoutSink,
                   public ITfKeyEventSink,
                   public ITfCompositionSink,
                   public ITfThreadFocusSink,
                   public ITfActiveLanguageProfileNotifySink,
                   public ITfDisplayAttributeProvider {
 public:
  EchoImeTsf();
  virtual ~EchoImeTsf();

  // IUnknown
  STDMETHODIMP QueryInterface(REFIID riid, void** ppvObject) override;
  STDMETHODIMP_(ULONG) AddRef() override;
  STDMETHODIMP_(ULONG) Release() override;

  // ITfTextInputProcessor / Ex
  STDMETHODIMP Activate(ITfThreadMgr* pThreadMgr, TfClientId tfClientId) override;
  STDMETHODIMP Deactivate() override;
  STDMETHODIMP ActivateEx(ITfThreadMgr* pThreadMgr, TfClientId tfClientId, DWORD dwFlags) override;

  // ITfThreadMgrEventSink
  STDMETHODIMP OnInitDocumentMgr(ITfDocumentMgr* pDocMgr) override;
  STDMETHODIMP OnUninitDocumentMgr(ITfDocumentMgr* pDocMgr) override;
  STDMETHODIMP OnSetFocus(ITfDocumentMgr* pDocMgrFocus, ITfDocumentMgr* pDocMgrPrevFocus) override;
  STDMETHODIMP OnPushContext(ITfContext* pContext) override;
  STDMETHODIMP OnPopContext(ITfContext* pContext) override;

  // ITfTextEditSink
  STDMETHODIMP OnEndEdit(ITfContext* pic, TfEditCookie ecReadOnly, ITfEditRecord* pEditRecord) override;

  // ITfTextLayoutSink
  STDMETHODIMP OnLayoutChange(ITfContext* pContext, TfLayoutCode lcode, ITfContextView* pContextView) override;

  // ITfKeyEventSink
  STDMETHODIMP OnSetFocus(BOOL fForeground) override;
  STDMETHODIMP OnTestKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
  STDMETHODIMP OnKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
  STDMETHODIMP OnTestKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
  STDMETHODIMP OnKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
  STDMETHODIMP OnPreservedKey(ITfContext* pContext, REFGUID rguid, BOOL* pfEaten) override;

  // ITfThreadFocusSink
  STDMETHODIMP OnSetThreadFocus() override;
  STDMETHODIMP OnKillThreadFocus() override;

  // ITfActiveLanguageProfileNotifySink
  STDMETHODIMP OnActivated(REFCLSID clsid, REFGUID guidProfile, BOOL isActivated) override;

  // ITfCompositionSink
  STDMETHODIMP OnCompositionTerminated(TfEditCookie ecWrite, ITfComposition* pComposition) override;

  // ITfDisplayAttributeProvider
  STDMETHODIMP EnumDisplayAttributeInfo(IEnumTfDisplayAttributeInfo** ppEnum) override;
  STDMETHODIMP GetDisplayAttributeInfo(REFGUID guidInfo, ITfDisplayAttributeInfo** ppInfo) override;

  // 供编辑会话与语言栏回调
  void SetComposition(ITfComposition* pComp);
  ITfComposition* GetComposition() const { return composition_.Get(); }
  void ClearCompositionRef() { composition_.Release(); }
  TfGuidAtom InputDisplayAtom() const { return display_atom_; }
  void ReportCaretRect(const RECT& rc);
  void ToggleAsciiMode();
  void ShowContextMenu(int32_t x, int32_t y);
  void NotifyLangBarUpdate();
  bool IsAsciiMode() const { return ipc_.is_ascii_mode(); }
  void ApplyKeyReplyInSession(TfEditCookie ec, ITfContext* ctx, const echoime::IpcKeyReply& reply);
  void QueryCaretInSession(TfEditCookie ec, ITfContext* ctx, ITfContextView* view);
  void ReadSurroundingInSession(TfEditCookie ec, ITfContext* ctx);
  void EndCompositionInSession(TfEditCookie ec, ITfContext* ctx, ITfComposition* comp, bool clear_text);

 private:
  bool InitThreadMgrSinks();
  void UninitThreadMgrSinks();
  bool InitTextEditSink(ITfDocumentMgr* pDocMgr);
  bool InitKeyEventSink();
  void UninitKeyEventSink();
  bool InitDisplayAttributeAtom();
  bool InitLangBarButton();
  void UninitLangBarButton();

  void ProcessKey(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten,
                  bool is_test = false);
  void DispatchKeyReply(ITfContext* pContext, echoime::IpcKeyReply&& reply, bool prev_ascii,
                        bool allow_sync);
  void RequestUpdateCaret(ITfContext* pContext);
  void AbortComposition(ITfContext* pContext);
  void ResetPendingTestKeys();
  std::string CurrentAppName() const;

  struct PendingTestKey {
    bool valid = false;
    WPARAM wparam = 0;
    LPARAM lparam = 0;
    BOOL eaten = FALSE;
    bool has_deferred_reply = false;
    bool deferred_prev_ascii = false;
    echoime::IpcKeyReply deferred_reply;
  };

  LONG ref_count_ = 1;
  ComPtr<ITfThreadMgr> thread_mgr_;
  TfClientId client_id_ = TF_CLIENTID_NULL;
  DWORD thread_mgr_sink_cookie_ = TF_INVALID_COOKIE;
  DWORD thread_focus_cookie_ = TF_INVALID_COOKIE;
  DWORD active_profile_cookie_ = TF_INVALID_COOKIE;

  ComPtr<ITfContext> text_edit_ctx_;
  DWORD text_edit_cookie_ = TF_INVALID_COOKIE;
  DWORD text_layout_cookie_ = TF_INVALID_COOKIE;

  ComPtr<ITfComposition> composition_;
  TfGuidAtom display_atom_ = TF_INVALID_GUIDATOM;
  ComPtr<ITfLangBarItem> lang_bar_btn_;
  EchoLangBarButton* lang_bar_btn_raw_ = nullptr;
  ULONGLONG last_menu_ms_ = 0;

  PendingTestKey test_key_down_;
  PendingTestKey test_key_up_;
  BYTE key_state_[256] = {0};

  std::string cached_left_ctx_;
  std::string cached_right_ctx_;
  bool has_cached_surrounding_ = false;
  bool cached_is_private_input_ = false;

  echoime::IpcClient ipc_;
};
