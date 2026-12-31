/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * Windows TSF 文本服务核心实现（参考 rime/weasel WeaselTSF，GPL-3.0）。
 */
#include "tsf_service.h"
#include "key_event.h"
#include <cstring>

namespace {

class LambdaEditSession : public ITfEditSession {
 public:
  enum class Mode { ApplyReply, QueryCaret, QuerySurrounding, EndComp };

  LambdaEditSession(EchoImeTsf* svc, ITfContext* ctx, Mode mode)
      : svc_(svc), ctx_(ctx), mode_(mode) {
    svc_->AddRef();
  }
  virtual ~LambdaEditSession() { svc_->Release(); }

  echoime::IpcKeyReply reply;
  ComPtr<ITfContextView> view;
  ComPtr<ITfComposition> comp;
  bool clear_text = true;

  STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfEditSession)) {
      *ppv = static_cast<ITfEditSession*>(this);
      AddRef();
      return S_OK;
    }
    return E_NOINTERFACE;
  }

  STDMETHODIMP_(ULONG) AddRef() override { return InterlockedIncrement(&ref_); }
  STDMETHODIMP_(ULONG) Release() override {
    LONG r = InterlockedDecrement(&ref_);
    if (r == 0) delete this;
    return r;
  }

  STDMETHODIMP DoEditSession(TfEditCookie ec) override {
    switch (mode_) {
      case Mode::ApplyReply:
        svc_->ApplyKeyReplyInSession(ec, ctx_.Get(), reply);
        break;
      case Mode::QueryCaret:
        if (view) svc_->QueryCaretInSession(ec, ctx_.Get(), view.Get());
        break;
      case Mode::QuerySurrounding:
        svc_->ReadSurroundingInSession(ec, ctx_.Get());
        break;
      case Mode::EndComp:
        svc_->EndCompositionInSession(ec, ctx_.Get(), comp.Get(), clear_text);
        break;
    }
    return S_OK;
  }

 private:
  LONG ref_ = 1;
  EchoImeTsf* svc_;
  ComPtr<ITfContext> ctx_;
  Mode mode_;
};

static bool IsRangeCovered(TfEditCookie ec, ITfRange* test_range, ITfRange* cover_range) {
  LONG res = 0;
  if (cover_range->CompareStart(ec, test_range, TF_ANCHOR_START, &res) != S_OK || res > 0)
    return false;
  if (cover_range->CompareEnd(ec, test_range, TF_ANCHOR_END, &res) != S_OK || res < 0)
    return false;
  return true;
}

static bool IsHighSurrogate(WCHAR c) {
  return c >= 0xD800 && c <= 0xDBFF;
}

static bool IsLowSurrogate(WCHAR c) {
  return c >= 0xDC00 && c <= 0xDFFF;
}

static bool IsModifierKeycode(int32_t kc) {
  return kc >= 0xffe1 && kc <= 0xffee;
}

static bool IsExpectedNumericPunctPair(WCHAR existing, WCHAR replacement_first) {
  return (existing == 0xFF1A && replacement_first == L':') ||
         (existing == 0x3002 && replacement_first == L'.') ||
         (existing == 0xFF0C && replacement_first == L',') ||
         (existing == 0xFF5E && replacement_first == L'~');
}

static bool IsKnownClosingPairPunct(WCHAR ch) {
  switch (ch) {
    case 0xFF09:  // ）
    case 0x3011:  // 】
    case 0x300B:  // 》
    case 0x300D:  // 」
    case 0x300F:  // 』
    case 0x201D:  // ”
    case 0x2019:  // ’
    case 0x3009:  // 〉
    case L'"':
    case L'\'':
    case L')':
    case L']':
    case L'}':
    case L'>':
      return true;
    default:
      return false;
  }
}

static std::wstring TrailingUtf16Char(const std::wstring& s) {
  if (s.empty()) return {};
  if (s.size() >= 2 && IsLowSurrogate(s[s.size() - 1]) && IsHighSurrogate(s[s.size() - 2])) {
    return s.substr(s.size() - 2, 2);
  }
  return s.substr(s.size() - 1, 1);
}

static bool IsInputScopePrivate(TfEditCookie ec, ITfContext* ctx, ITfRange* range) {
  if (!ctx || !range) return false;
  ComPtr<ITfReadOnlyProperty> ro_prop;
  if (FAILED(ctx->GetAppProperty(kEchoPropInputScope, ro_prop.Put())) || !ro_prop) {
    ComPtr<ITfProperty> prop;
    if (SUCCEEDED(ctx->GetProperty(kEchoPropInputScope, prop.Put())) && prop) {
      ro_prop = prop.Get();
    }
  }
  if (!ro_prop) return false;

  VARIANT var;
  VariantInit(&var);
  HRESULT hr = ro_prop->GetValue(ec, range, &var);
  if (hr != S_OK) {
    VariantClear(&var);
    return false;
  }
  bool is_private = false;
  if (var.vt == VT_UNKNOWN && var.punkVal != nullptr) {
    ComPtr<ITfInputScope> scope;
    if (SUCCEEDED(var.punkVal->QueryInterface(kEchoIidTfInputScope,
                                              reinterpret_cast<void**>(scope.Put()))) &&
        scope) {
      InputScope* scopes = nullptr;
      UINT count = 0;
      if (SUCCEEDED(scope->GetInputScopes(&scopes, &count)) && scopes) {
        for (UINT i = 0; i < count; ++i) {
          if (scopes[i] == IS_PASSWORD || scopes[i] == IS_PRIVATE ||
              scopes[i] == IS_NUMERIC_PASSWORD || scopes[i] == IS_ALPHANUMERIC_PIN ||
              scopes[i] == IS_ALPHANUMERIC_PIN_SET) {
            is_private = true;
            break;
          }
        }
        CoTaskMemFree(scopes);
      }
    }
  }
  VariantClear(&var);
  return is_private;
}

}  // namespace

EchoImeTsf::EchoImeTsf() {
  DllAddRef();
}

EchoImeTsf::~EchoImeTsf() {
  DllRelease();
}

STDMETHODIMP EchoImeTsf::QueryInterface(REFIID riid, void** ppvObject) {
  if (!ppvObject) return E_INVALIDARG;
  *ppvObject = nullptr;
  if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfTextInputProcessor)) {
    *ppvObject = static_cast<ITfTextInputProcessor*>(this);
  } else if (IsEqualIID(riid, IID_ITfTextInputProcessorEx)) {
    *ppvObject = static_cast<ITfTextInputProcessorEx*>(this);
  } else if (IsEqualIID(riid, IID_ITfThreadMgrEventSink)) {
    *ppvObject = static_cast<ITfThreadMgrEventSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfTextEditSink)) {
    *ppvObject = static_cast<ITfTextEditSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfTextLayoutSink)) {
    *ppvObject = static_cast<ITfTextLayoutSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfKeyEventSink)) {
    *ppvObject = static_cast<ITfKeyEventSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfCompositionSink)) {
    *ppvObject = static_cast<ITfCompositionSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfThreadFocusSink)) {
    *ppvObject = static_cast<ITfThreadFocusSink*>(this);
  } else if (IsEqualIID(riid, IID_ITfActiveLanguageProfileNotifySink)) {
    *ppvObject = static_cast<ITfActiveLanguageProfileNotifySink*>(this);
  } else if (IsEqualIID(riid, IID_ITfDisplayAttributeProvider)) {
    *ppvObject = static_cast<ITfDisplayAttributeProvider*>(this);
  } else {
    return E_NOINTERFACE;
  }
  AddRef();
  return S_OK;
}

STDMETHODIMP_(ULONG) EchoImeTsf::AddRef() {
  return InterlockedIncrement(&ref_count_);
}

STDMETHODIMP_(ULONG) EchoImeTsf::Release() {
  LONG r = InterlockedDecrement(&ref_count_);
  if (r == 0) delete this;
  return r;
}

std::string EchoImeTsf::CurrentAppName() const {
  WCHAR path[MAX_PATH] = {0};
  if (GetModuleFileNameW(nullptr, path, MAX_PATH) == 0) return {};
  const WCHAR* slash = wcsrchr(path, L'\\');
  return echoime::WideToUtf8(slash ? slash + 1 : path);
}

STDMETHODIMP EchoImeTsf::Activate(ITfThreadMgr* pThreadMgr, TfClientId tfClientId) {
  return ActivateEx(pThreadMgr, tfClientId, 0);
}

void EchoImeTsf::ResetPendingTestKeys() {
  test_key_down_ = {};
  test_key_up_ = {};
}

STDMETHODIMP EchoImeTsf::ActivateEx(ITfThreadMgr* pThreadMgr, TfClientId tfClientId, DWORD) {
  if (!pThreadMgr) return E_INVALIDARG;
  if (thread_mgr_) {
    Deactivate();
  }
  thread_mgr_ = pThreadMgr;
  client_id_ = tfClientId;
  ResetPendingTestKeys();
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
  cached_is_private_input_ = false;

  if (!InitThreadMgrSinks() || !InitKeyEventSink()) {
    Deactivate();
    return E_FAIL;
  }

  InitDisplayAttributeAtom();
  InitLangBarButton();

  ComPtr<ITfDocumentMgr> doc_mgr;
  if (thread_mgr_->GetFocus(doc_mgr.Put()) == S_OK && doc_mgr) {
    InitTextEditSink(doc_mgr.Get());
  }

  ipc_.StartSession(CurrentAppName());
  ipc_.FocusIn(true);
  NotifyLangBarUpdate();
  return S_OK;
}

STDMETHODIMP EchoImeTsf::Deactivate() {
  ResetPendingTestKeys();
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
  cached_is_private_input_ = false;
  if (composition_) {
    AbortComposition(text_edit_ctx_.Get());
  }
  ipc_.FocusOut();
  ipc_.EndSession();
  InitTextEditSink(nullptr);
  UninitLangBarButton();
  UninitKeyEventSink();
  UninitThreadMgrSinks();
  composition_.Release();
  thread_mgr_.Release();
  client_id_ = TF_CLIENTID_NULL;
  return S_OK;
}

bool EchoImeTsf::InitThreadMgrSinks() {
  ComPtr<ITfSource> src;
  if (FAILED(thread_mgr_->QueryInterface(IID_ITfSource, reinterpret_cast<void**>(src.Put()))))
    return false;
  if (FAILED(src->AdviseSink(IID_ITfThreadMgrEventSink,
                             static_cast<ITfThreadMgrEventSink*>(this),
                             &thread_mgr_sink_cookie_)))
    return false;
  src->AdviseSink(IID_ITfThreadFocusSink, static_cast<ITfThreadFocusSink*>(this),
                  &thread_focus_cookie_);
  src->AdviseSink(IID_ITfActiveLanguageProfileNotifySink,
                  static_cast<ITfActiveLanguageProfileNotifySink*>(this),
                  &active_profile_cookie_);
  return true;
}

void EchoImeTsf::UninitThreadMgrSinks() {
  if (!thread_mgr_) return;
  ComPtr<ITfSource> src;
  if (SUCCEEDED(thread_mgr_->QueryInterface(IID_ITfSource, reinterpret_cast<void**>(src.Put())))) {
    if (thread_mgr_sink_cookie_ != TF_INVALID_COOKIE) {
      src->UnadviseSink(thread_mgr_sink_cookie_);
      thread_mgr_sink_cookie_ = TF_INVALID_COOKIE;
    }
    if (thread_focus_cookie_ != TF_INVALID_COOKIE) {
      src->UnadviseSink(thread_focus_cookie_);
      thread_focus_cookie_ = TF_INVALID_COOKIE;
    }
    if (active_profile_cookie_ != TF_INVALID_COOKIE) {
      src->UnadviseSink(active_profile_cookie_);
      active_profile_cookie_ = TF_INVALID_COOKIE;
    }
  }
}

bool EchoImeTsf::InitTextEditSink(ITfDocumentMgr* pDocMgr) {
  if (text_edit_ctx_) {
    ComPtr<ITfSource> src;
    if (SUCCEEDED(text_edit_ctx_->QueryInterface(IID_ITfSource, reinterpret_cast<void**>(src.Put())))) {
      if (text_edit_cookie_ != TF_INVALID_COOKIE) src->UnadviseSink(text_edit_cookie_);
      if (text_layout_cookie_ != TF_INVALID_COOKIE) src->UnadviseSink(text_layout_cookie_);
    }
    text_edit_ctx_.Release();
    text_edit_cookie_ = TF_INVALID_COOKIE;
    text_layout_cookie_ = TF_INVALID_COOKIE;
  }
  if (!pDocMgr) return true;
  if (FAILED(pDocMgr->GetTop(text_edit_ctx_.Put())) || !text_edit_ctx_) return true;

  ComPtr<ITfSource> src;
  if (SUCCEEDED(text_edit_ctx_->QueryInterface(IID_ITfSource, reinterpret_cast<void**>(src.Put())))) {
    src->AdviseSink(IID_ITfTextEditSink, static_cast<ITfTextEditSink*>(this), &text_edit_cookie_);
    src->AdviseSink(IID_ITfTextLayoutSink, static_cast<ITfTextLayoutSink*>(this), &text_layout_cookie_);
  }
  return true;
}

bool EchoImeTsf::InitKeyEventSink() {
  ComPtr<ITfKeystrokeMgr> km;
  if (FAILED(thread_mgr_->QueryInterface(IID_ITfKeystrokeMgr, reinterpret_cast<void**>(km.Put()))))
    return false;
  return SUCCEEDED(km->AdviseKeyEventSink(client_id_, static_cast<ITfKeyEventSink*>(this), TRUE));
}

void EchoImeTsf::UninitKeyEventSink() {
  if (!thread_mgr_) return;
  ComPtr<ITfKeystrokeMgr> km;
  if (SUCCEEDED(thread_mgr_->QueryInterface(IID_ITfKeystrokeMgr, reinterpret_cast<void**>(km.Put())))) {
    km->UnadviseKeyEventSink(client_id_);
  }
}

bool EchoImeTsf::InitDisplayAttributeAtom() {
  ComPtr<ITfCategoryMgr> cat;
  if (FAILED(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                              IID_ITfCategoryMgr, reinterpret_cast<void**>(cat.Put()))))
    return false;
  return SUCCEEDED(cat->RegisterGUID(GUID_EchoImeDisplayAttributeInput, &display_atom_));
}

STDMETHODIMP EchoImeTsf::OnInitDocumentMgr(ITfDocumentMgr*) { return S_OK; }
STDMETHODIMP EchoImeTsf::OnUninitDocumentMgr(ITfDocumentMgr*) { return S_OK; }

STDMETHODIMP EchoImeTsf::OnSetFocus(ITfDocumentMgr* pDocMgrFocus, ITfDocumentMgr* pDocMgrPrevFocus) {
  ResetPendingTestKeys();
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
  cached_is_private_input_ = false;
  if (composition_) {
    ComPtr<ITfContext> prev_ctx = text_edit_ctx_;
    if (!prev_ctx && pDocMgrPrevFocus) {
      pDocMgrPrevFocus->GetTop(prev_ctx.Put());
    }
    AbortComposition(prev_ctx.Get());
  }
  InitTextEditSink(pDocMgrFocus);
  if (pDocMgrFocus) {
    ipc_.FocusIn(true);
    NotifyLangBarUpdate();
    if (text_edit_ctx_) {
      RequestUpdateCaret(text_edit_ctx_.Get());
    }
  } else {
    ipc_.FocusOut();
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnPushContext(ITfContext*) { return S_OK; }
STDMETHODIMP EchoImeTsf::OnPopContext(ITfContext*) { return S_OK; }

STDMETHODIMP EchoImeTsf::OnEndEdit(ITfContext* pic, TfEditCookie ecReadOnly, ITfEditRecord* pEditRecord) {
  BOOL sel_changed = FALSE;
  if (pEditRecord->GetSelectionStatus(&sel_changed) == S_OK && sel_changed && composition_) {
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (pic->GetSelection(ecReadOnly, TF_DEFAULT_SELECTION, 1, &sel, &fetched) == S_OK && fetched == 1) {
      if (sel.range) {
        ComPtr<ITfRange> comp_range;
        if (composition_->GetRange(comp_range.Put()) == S_OK && comp_range) {
          if (!IsRangeCovered(ecReadOnly, sel.range, comp_range.Get())) {
            AbortComposition(pic);
          }
        }
        sel.range->Release();
      }
    }
  }
  if (!composition_) {
    ReadSurroundingInSession(ecReadOnly, pic);
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnLayoutChange(ITfContext* pContext, TfLayoutCode lcode, ITfContextView*) {
  if (composition_ && pContext == text_edit_ctx_.Get() && lcode == TF_LC_CHANGE) {
    RequestUpdateCaret(pContext);
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnSetFocus(BOOL fForeground) {
  ResetPendingTestKeys();
  if (fForeground) {
    cached_is_private_input_ = false;
    ipc_.FocusIn(true);
  } else {
    cached_left_ctx_.clear();
    cached_right_ctx_.clear();
    has_cached_surrounding_ = false;
    cached_is_private_input_ = false;
    ipc_.FocusOut();
    if (composition_) AbortComposition(text_edit_ctx_.Get());
  }
  return S_OK;
}

static bool IsPasswordEditControl(HWND focus) {
  if (!focus) return false;
  WCHAR cls[64] = {0};
  int len = GetClassNameW(focus, cls, 64);
  if (len <= 0) return false;
  bool is_edit = (_wcsicmp(cls, L"Edit") == 0) ||
                 (_wcsnicmp(cls, L"RICHEDIT", 8) == 0) ||
                 (_wcsnicmp(cls, L"RichEdit", 8) == 0);
  if (!is_edit) return false;
  if ((GetWindowLongW(focus, GWL_STYLE) & ES_PASSWORD) != 0) return true;
  return SendMessageW(focus, EM_GETPASSWORDCHAR, 0, 0) != 0;
}

void EchoImeTsf::DispatchKeyReply(ITfContext* pContext, echoime::IpcKeyReply&& reply,
                                  bool prev_ascii, bool allow_sync) {
  bool reply_is_composing = reply.is_composing;
  bool reply_is_ascii_mode = reply.is_ascii_mode;
  bool prefer_sync = allow_sync &&
                     (!reply.commit.empty() || reply.delete_before > 0 || reply.delete_next);

  if (pContext && (!reply.commit.empty() || reply.is_composing || composition_ ||
                   reply.cursor_delta != 0 || reply.delete_before > 0 || reply.delete_next)) {
    auto* es = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::ApplyReply);
    es->reply = std::move(reply);
    HRESULT session_hr = S_OK;
    DWORD flags = prefer_sync ? (TF_ES_SYNC | TF_ES_READWRITE)
                              : (TF_ES_ASYNCDONTCARE | TF_ES_READWRITE);
    HRESULT call_hr = pContext->RequestEditSession(client_id_, es, flags, &session_hr);
    if (prefer_sync && (call_hr == TF_E_SYNCHRONOUS || session_hr == TF_E_SYNCHRONOUS)) {
      session_hr = S_OK;
      (void)pContext->RequestEditSession(
          client_id_, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &session_hr);
    }
    es->Release();
  }
  if (pContext && (reply_is_composing || reply_is_ascii_mode != prev_ascii)) {
    RequestUpdateCaret(pContext);
  }
  if (reply_is_ascii_mode != prev_ascii) {
    NotifyLangBarUpdate();
  }
}

void EchoImeTsf::ProcessKey(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten,
                            bool is_test) {
  *pfEaten = FALSE;
  echoime::KeyEvent ke;
  GetKeyboardState(key_state_);
  if (!echoime::ConvertWinKeyEvent(static_cast<UINT>(wParam), lParam, key_state_, ke)) {
    return;
  }

  // 非组合态按下键时，若尚未拿到当前输入框的前后文，尝试一次只读同步会话读取（宿主拒绝时自动回退）
  if (pContext && !composition_ && !has_cached_surrounding_ &&
      (ke.mask & echoime::kReleaseMask) == 0) {
    auto* ses = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::QuerySurrounding);
    HRESULT hr = S_OK;
    (void)pContext->RequestEditSession(client_id_, ses, TF_ES_SYNC | TF_ES_READ, &hr);
    ses->Release();
  }

  bool prev_ascii = ipc_.is_ascii_mode();
  bool is_password = IsPasswordEditControl(GetFocus()) || cached_is_private_input_;
  bool send_surrounding = !is_password && !composition_ && has_cached_surrounding_;
  echoime::IpcKeyReply reply = ipc_.ProcessKey(
      ke.keycode, ke.mask, send_surrounding, cached_left_ctx_, cached_right_ctx_, is_password);
  if (!reply.ok) {
    return;
  }
  *pfEaten = reply.eaten ? TRUE : FALSE;
  bool doc_changed = !reply.commit.empty() || reply.delete_before > 0 || reply.delete_next ||
                     reply.cursor_delta != 0 ||
                     (!reply.eaten && (ke.mask & echoime::kReleaseMask) == 0 &&
                      !IsModifierKeycode(ke.keycode));
  if (doc_changed) {
    has_cached_surrounding_ = false;
  }

  // TSF 契约要求 OnTestKeyDown/OnTestKeyUp 不做同步文档改写：
  // - 若本键被吞（eaten == true），把编辑会话延后到紧随其后的 OnKeyDown/OnKeyUp 执行；
  // - 若不被吞（eaten == false），宿主不会再调 OnKeyDown，仅用异步会话按需执行（如空配对 delete_next）。
  if (is_test && reply.eaten) {
    PendingTestKey& slot = ((ke.mask & echoime::kReleaseMask) != 0) ? test_key_up_ : test_key_down_;
    slot.valid = true;
    slot.wparam = wParam;
    slot.lparam = lParam;
    slot.eaten = TRUE;
    slot.has_deferred_reply = true;
    slot.deferred_prev_ascii = prev_ascii;
    slot.deferred_reply = std::move(reply);
    return;
  }

  DispatchKeyReply(pContext, std::move(reply), prev_ascii, !is_test);
}

STDMETHODIMP EchoImeTsf::OnTestKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  if (!pfEaten) return E_INVALIDARG;
  test_key_up_ = {};
  if (test_key_down_.valid && test_key_down_.eaten &&
      test_key_down_.wparam == wParam && test_key_down_.lparam == lParam) {
    *pfEaten = TRUE;
    return S_OK;
  }
  test_key_down_ = {};
  ProcessKey(pContext, wParam, lParam, pfEaten, true);
  if (!test_key_down_.valid) {
    test_key_down_.valid = true;
    test_key_down_.wparam = wParam;
    test_key_down_.lparam = lParam;
    test_key_down_.eaten = *pfEaten;
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  if (!pfEaten) return E_INVALIDARG;
  test_key_up_ = {};
  if (test_key_down_.valid && test_key_down_.wparam == wParam && test_key_down_.lparam == lParam) {
    PendingTestKey pending = std::move(test_key_down_);
    test_key_down_ = {};
    *pfEaten = pending.eaten;
    if (pending.has_deferred_reply) {
      DispatchKeyReply(pContext, std::move(pending.deferred_reply), pending.deferred_prev_ascii,
                       true);
    }
    return S_OK;
  }
  test_key_down_ = {};
  ProcessKey(pContext, wParam, lParam, pfEaten, false);
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnTestKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  if (!pfEaten) return E_INVALIDARG;
  test_key_down_ = {};
  if (test_key_up_.valid && test_key_up_.eaten &&
      test_key_up_.wparam == wParam && test_key_up_.lparam == lParam) {
    *pfEaten = TRUE;
    return S_OK;
  }
  test_key_up_ = {};
  ProcessKey(pContext, wParam, lParam, pfEaten, true);
  if (!test_key_up_.valid) {
    test_key_up_.valid = true;
    test_key_up_.wparam = wParam;
    test_key_up_.lparam = lParam;
    test_key_up_.eaten = *pfEaten;
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  if (!pfEaten) return E_INVALIDARG;
  test_key_down_ = {};
  if (test_key_up_.valid && test_key_up_.wparam == wParam && test_key_up_.lparam == lParam) {
    PendingTestKey pending = std::move(test_key_up_);
    test_key_up_ = {};
    *pfEaten = pending.eaten;
    if (pending.has_deferred_reply) {
      DispatchKeyReply(pContext, std::move(pending.deferred_reply), pending.deferred_prev_ascii,
                       true);
    }
    return S_OK;
  }
  test_key_up_ = {};
  ProcessKey(pContext, wParam, lParam, pfEaten, false);
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnPreservedKey(ITfContext*, REFGUID, BOOL* pfEaten) {
  *pfEaten = FALSE;
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnSetThreadFocus() {
  ipc_.FocusIn(true);
  NotifyLangBarUpdate();
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnKillThreadFocus() {
  ResetPendingTestKeys();
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
  cached_is_private_input_ = false;
  ipc_.FocusOut();
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnActivated(REFCLSID clsid, REFGUID guidProfile, BOOL isActivated) {
  if (IsEqualCLSID(clsid, CLSID_EchoImeTextService) && IsEqualGUID(guidProfile, GUID_EchoImeProfile)) {
    if (isActivated) {
      ipc_.FocusIn(true);
      NotifyLangBarUpdate();
    } else {
      ipc_.FocusOut();
    }
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnCompositionTerminated(TfEditCookie, ITfComposition* pComposition) {
  if (composition_.Get() == pComposition) {
    composition_.Release();
    ipc_.ClearComposition();
  }
  return S_OK;
}

void EchoImeTsf::SetComposition(ITfComposition* pComp) {
  composition_ = pComp;
}

void EchoImeTsf::ApplyKeyReplyInSession(TfEditCookie ec, ITfContext* ctx, const echoime::IpcKeyReply& reply) {
  if (!ctx) return;

  auto shiftCaret = [&](ITfRange* range, int32_t delta) -> bool {
    if (!range || delta == 0) return true;
    LONG shifted = 0;
    HRESULT hr = S_OK;
    if (delta < 0) {
      hr = range->ShiftStart(ec, static_cast<LONG>(delta), &shifted, nullptr);
      if (FAILED(hr) || shifted == 0) return false;
      return SUCCEEDED(range->Collapse(ec, TF_ANCHOR_START));
    } else {
      hr = range->ShiftEnd(ec, static_cast<LONG>(delta), &shifted, nullptr);
      if (FAILED(hr) || shifted == 0) return false;
      return SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END));
    }
  };

  auto applySelection = [&](ITfRange* range) {
    if (!range) return;
    TF_SELECTION sel{};
    sel.range = range;
    sel.style.ase = TF_AE_NONE;
    sel.style.fInterimChar = FALSE;
    (void)ctx->SetSelection(ec, 1, &sel);
  };

  // 1. 先处理数字间符号回退替换（delete_before > 0）或正常提交文本
  if (reply.delete_before > 0) {
    if (composition_) {
      ComPtr<ITfComposition> old = composition_;
      EndCompositionInSession(ec, ctx, old.Get(), true);
    }
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (SUCCEEDED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
        fetched == 1 && sel.range) {
      ComPtr<ITfRange> range;
      range.Attach(sel.range);
      bool replaced = false;
      BOOL sel_empty = FALSE;
      if (reply.delete_before <= 16 &&
          SUCCEEDED(range->IsEmpty(ec, &sel_empty)) && sel_empty) {
        ComPtr<ITfRange> probe;
        if (SUCCEEDED(range->Clone(probe.Put())) && probe) {
          LONG want = -static_cast<LONG>(reply.delete_before);
          LONG shifted = 0;
          if (SUCCEEDED(probe->ShiftStart(ec, want, &shifted, nullptr)) && shifted == want) {
            WCHAR existing[20] = {0};
            ULONG got = 0;
            if (SUCCEEDED(probe->GetText(ec, 0, existing, 16, &got)) &&
                got == reply.delete_before && got == 1 && !reply.commit.empty() &&
                IsExpectedNumericPunctPair(existing[0], reply.commit[0])) {
              if (SUCCEEDED(probe->SetText(ec, 0, reply.commit.c_str(),
                                           static_cast<LONG>(reply.commit.size())))) {
                range = probe;
                replaced = true;
              }
            }
          }
        }
      }
      if (!replaced) {
        // 异步竞态、校验不匹配或存在非空选区时，绝不篡改选区前正文，仅安全插入末尾完整 UTF-16 字符
        std::wstring tail = TrailingUtf16Char(reply.commit);
        if (!tail.empty()) {
          if (SUCCEEDED(range->SetText(ec, 0, tail.c_str(), static_cast<LONG>(tail.size())))) {
            replaced = true;
          }
        }
      }
      if (replaced && SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END))) {
        (void)shiftCaret(range.Get(), reply.cursor_delta);
        applySelection(range.Get());
      }
    }
  } else if (!reply.commit.empty()) {
    if (composition_) {
      ComPtr<ITfRange> range;
      if (composition_->GetRange(range.Put()) == S_OK && range) {
        HRESULT set_hr =
            range->SetText(ec, 0, reply.commit.c_str(), static_cast<LONG>(reply.commit.size()));
        if (SUCCEEDED(set_hr)) {
          if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END))) {
            (void)shiftCaret(range.Get(), reply.cursor_delta);
            applySelection(range.Get());
          }
          ComPtr<ITfComposition> old = composition_;
          composition_.Release();
          old->EndComposition(ec);
        }
      }
    } else {
      ComPtr<ITfInsertAtSelection> ias;
      if (SUCCEEDED(ctx->QueryInterface(IID_ITfInsertAtSelection, reinterpret_cast<void**>(ias.Put())))) {
        ComPtr<ITfRange> range;
        if (SUCCEEDED(ias->InsertTextAtSelection(ec, 0, reply.commit.c_str(),
                                                 static_cast<LONG>(reply.commit.size()), range.Put())) &&
            range) {
          if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END))) {
            (void)shiftCaret(range.Get(), reply.cursor_delta);
            applySelection(range.Get());
          }
        }
      }
    }
  } else if (reply.cursor_delta != 0) {
    // 跳过自动配对补全的右半边标点（无提交文本，仅移动光标）
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (SUCCEEDED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
        fetched == 1 && sel.range) {
      ComPtr<ITfRange> range;
      range.Attach(sel.range);
      if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END)) &&
          shiftCaret(range.Get(), reply.cursor_delta)) {
        applySelection(range.Get());
      }
    }
  }

  // 空配对退格成对删：确认光标后确为已知闭合标点后再删除，避免误删正文或劈开代理对
  if (reply.delete_next) {
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (SUCCEEDED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
        fetched == 1 && sel.range) {
      ComPtr<ITfRange> range;
      range.Attach(sel.range);
      BOOL sel_empty = FALSE;
      if (SUCCEEDED(range->IsEmpty(ec, &sel_empty)) && sel_empty) {
        LONG shifted = 0;
        if (SUCCEEDED(range->ShiftEnd(ec, 1, &shifted, nullptr)) && shifted == 1) {
          WCHAR next_ch[2] = {0};
          ULONG got = 0;
          if (SUCCEEDED(range->GetText(ec, 0, next_ch, 1, &got)) && got == 1 &&
              IsKnownClosingPairPunct(next_ch[0])) {
            (void)range->SetText(ec, 0, L"", 0);
          }
        }
      }
    }
  }

  // 2. 更新内嵌预编辑文本或结束组合
  if (reply.is_composing && !reply.preedit.empty()) {
    if (!composition_) {
      ComPtr<ITfInsertAtSelection> ias;
      ComPtr<ITfContextComposition> cc;
      ComPtr<ITfRange> range;
      if (SUCCEEDED(ctx->QueryInterface(IID_ITfInsertAtSelection, reinterpret_cast<void**>(ias.Put()))) &&
          SUCCEEDED(ctx->QueryInterface(IID_ITfContextComposition, reinterpret_cast<void**>(cc.Put()))) &&
          SUCCEEDED(ias->InsertTextAtSelection(ec, TF_IAS_QUERYONLY, nullptr, 0, range.Put())) &&
          range) {
        ComPtr<ITfComposition> comp;
        if (SUCCEEDED(cc->StartComposition(ec, range.Get(), static_cast<ITfCompositionSink*>(this), comp.Put())) &&
            comp) {
          composition_ = comp;
        }
      }
    }
    if (composition_) {
      ComPtr<ITfRange> range;
      if (composition_->GetRange(range.Put()) == S_OK && range) {
        if (SUCCEEDED(range->SetText(ec, 0, reply.preedit.c_str(),
                                     static_cast<LONG>(reply.preedit.size())))) {
          if (display_atom_ != TF_INVALID_GUIDATOM) {
            ComPtr<ITfProperty> prop;
            if (SUCCEEDED(ctx->GetProperty(GUID_PROP_ATTRIBUTE, prop.Put())) && prop) {
              VARIANT var;
              VariantInit(&var);
              var.vt = VT_I4;
              var.lVal = static_cast<LONG>(display_atom_);
              prop->SetValue(ec, range.Get(), &var);
            }
          }
          if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END))) {
            applySelection(range.Get());
          }
        }
      }
    }
  } else if (!reply.is_composing && composition_) {
    ComPtr<ITfComposition> old = composition_;
    EndCompositionInSession(ec, ctx, old.Get(), true);
  }

  if (!reply.is_composing && !composition_) {
    ReadSurroundingInSession(ec, ctx);
  }
}

void EchoImeTsf::EndCompositionInSession(TfEditCookie ec, ITfContext* ctx, ITfComposition* comp, bool clear_text) {
  if (!comp) return;
  ComPtr<ITfRange> range;
  if (clear_text && comp->GetRange(range.Put()) == S_OK && range) {
    HRESULT set_hr = range->SetText(ec, 0, L"", 0);
    if (FAILED(set_hr)) return;
  }
  if (composition_.Get() == comp) {
    composition_.Release();
  }
  comp->EndComposition(ec);
}

void EchoImeTsf::AbortComposition(ITfContext* pContext) {
  if (!composition_) return;
  ComPtr<ITfComposition> old_comp = composition_;
  composition_.Release();
  if (pContext) {
    auto* es = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::EndComp);
    es->comp = old_comp;
    es->clear_text = true;
    HRESULT session_hr = S_OK;
    HRESULT call_hr =
        pContext->RequestEditSession(client_id_, es, TF_ES_SYNC | TF_ES_READWRITE, &session_hr);
    if (call_hr == TF_E_SYNCHRONOUS || session_hr == TF_E_SYNCHRONOUS) {
      session_hr = S_OK;
      (void)pContext->RequestEditSession(
          client_id_, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &session_hr);
    }
    es->Release();
  }
  ipc_.ClearComposition();
}

void EchoImeTsf::QueryCaretInSession(TfEditCookie ec, ITfContext* ctx, ITfContextView* view) {
  ComPtr<ITfRange> range;
  if (composition_ && composition_->GetRange(range.Put()) == S_OK && range) {
    range->Collapse(ec, TF_ANCHOR_START);
  } else {
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched) != S_OK || fetched != 1)
      return;
    range.Attach(sel.range);
  }
  if (!range) return;
  RECT rc{};
  BOOL clipped = FALSE;
  if (view->GetTextExt(ec, range.Get(), &rc, &clipped) == S_OK && (rc.left != 0 || rc.top != 0)) {
    HWND fg = GetForegroundWindow();
    RECT fg_rc{};
    if (fg && GetWindowRect(fg, &fg_rc)) {
      if (rc.left < fg_rc.left || rc.left > fg_rc.right || rc.top < fg_rc.top || rc.top > fg_rc.bottom) {
        HWND focus = GetFocus();
        POINT pt{};
        if (focus && GetCaretPos(&pt) && ClientToScreen(focus, &pt)) {
          OffsetRect(&rc, pt.x - rc.left, pt.y - rc.top);
        } else {
          OffsetRect(&rc, fg_rc.left - rc.left, fg_rc.top - rc.top);
        }
      }
    }
    ReportCaretRect(rc);
  }
  if (!composition_) {
    ReadSurroundingInSession(ec, ctx);
  }
}

void EchoImeTsf::ReadSurroundingInSession(TfEditCookie ec, ITfContext* ctx) {
  if (!ctx) return;
  ComPtr<ITfRange> anchor;
  if (composition_ && composition_->GetRange(anchor.Put()) == S_OK && anchor) {
    // 使用当前组合区间作为锚点
  } else {
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched) == S_OK && fetched == 1 &&
        sel.range) {
      anchor.Attach(sel.range);
    }
  }

  bool is_private = IsPasswordEditControl(GetFocus());
  if (!is_private) {
    ComPtr<ITfRange> scope_range = anchor;
    if (!scope_range) {
      (void)ctx->GetStart(ec, scope_range.Put());
    }
    is_private = IsInputScopePrivate(ec, ctx, scope_range.Get());
  }
  cached_is_private_input_ = is_private;
  if (is_private) {
    cached_left_ctx_.clear();
    cached_right_ctx_.clear();
    has_cached_surrounding_ = true;
    return;
  }
  if (!anchor) return;

  auto read_range_utf8 = [&](ITfRange* rng, LONG delta, bool is_left, std::string& out) -> bool {
    ComPtr<ITfRange> r;
    if (FAILED(rng->Clone(r.Put())) || !r) return false;
    if (FAILED(r->Collapse(ec, is_left ? TF_ANCHOR_START : TF_ANCHOR_END))) return false;
    LONG shifted = 0;
    HRESULT shr = is_left ? r->ShiftStart(ec, delta, &shifted, nullptr)
                          : r->ShiftEnd(ec, delta, &shifted, nullptr);
    if (FAILED(shr)) return false;
    WCHAR wbuf[168] = {0};
    ULONG cap = is_left ? 160 : 24;
    ULONG got = 0;
    if (FAILED(r->GetText(ec, 0, wbuf, cap, &got))) return false;

    ULONG start = 0;
    ULONG end = got;
    if (is_left) {
      for (ULONG i = 0; i < got; ++i) {
        if (wbuf[i] == 0xFFFC || wbuf[i] == L'\0') {
          start = i + 1;
        }
      }
    } else {
      for (ULONG i = 0; i < got; ++i) {
        if (wbuf[i] == 0xFFFC || wbuf[i] == L'\0') {
          end = i;
          break;
        }
      }
    }

    // 丢弃截断窗口首部孤立低代理与尾部孤立高代理
    while (start < end && IsLowSurrogate(wbuf[start])) ++start;
    while (start < end && IsHighSurrogate(wbuf[end - 1])) --end;

    std::wstring clean;
    clean.reserve(end - start);
    for (ULONG i = start; i < end; ++i) {
      WCHAR ch = wbuf[i];
      if (IsHighSurrogate(ch)) {
        if (i + 1 < end && IsLowSurrogate(wbuf[i + 1])) {
          clean.push_back(ch);
          clean.push_back(wbuf[i + 1]);
          ++i;
        }
      } else if (!IsLowSurrogate(ch)) {
        clean.push_back(ch);
      }
    }
    out = echoime::WideToUtf8(clean);
    return true;
  };

  std::string left;
  std::string right;
  bool ok_l = read_range_utf8(anchor.Get(), -160, true, left);
  bool ok_r = read_range_utf8(anchor.Get(), 24, false, right);
  if (ok_l || ok_r) {
    if (ok_l) {
      cached_left_ctx_ = std::move(left);
    } else {
      cached_left_ctx_.clear();
    }
    if (ok_r) {
      cached_right_ctx_ = std::move(right);
    } else {
      cached_right_ctx_.clear();
    }
    has_cached_surrounding_ = true;
  } else {
    cached_left_ctx_.clear();
    cached_right_ctx_.clear();
    has_cached_surrounding_ = false;
  }
}

void EchoImeTsf::RequestUpdateCaret(ITfContext* pContext) {
  if (!pContext) return;
  ComPtr<ITfContextView> view;
  if (pContext->GetActiveView(view.Put()) != S_OK || !view) return;
  auto* es = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::QueryCaret);
  es->view = view;
  HRESULT hr = S_OK;
  pContext->RequestEditSession(client_id_, es, TF_ES_ASYNCDONTCARE | TF_ES_READ, &hr);
  es->Release();
}

void EchoImeTsf::ReportCaretRect(const RECT& rc) {
  ipc_.UpdateCaret(rc);
}

void EchoImeTsf::ToggleAsciiMode() {
  if (ipc_.ToggleOption("ascii_mode")) {
    NotifyLangBarUpdate();
  }
}

void EchoImeTsf::ShowContextMenu(int32_t x, int32_t y) {
  ULONGLONG now = GetTickCount64();
  if (now - last_menu_ms_ < 300) return;
  last_menu_ms_ = now;
  ipc_.ShowContextMenu(x, y);
}
