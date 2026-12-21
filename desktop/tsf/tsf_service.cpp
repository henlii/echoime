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

STDMETHODIMP EchoImeTsf::ActivateEx(ITfThreadMgr* pThreadMgr, TfClientId tfClientId, DWORD) {
  thread_mgr_ = pThreadMgr;
  client_id_ = tfClientId;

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

STDMETHODIMP EchoImeTsf::OnSetFocus(ITfDocumentMgr* pDocMgrFocus, ITfDocumentMgr*) {
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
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
  if (fForeground) {
    ipc_.FocusIn(true);
  } else {
    cached_left_ctx_.clear();
    cached_right_ctx_.clear();
    has_cached_surrounding_ = false;
    ipc_.FocusOut();
    if (text_edit_ctx_) AbortComposition(text_edit_ctx_.Get());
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

void EchoImeTsf::ProcessKey(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  *pfEaten = FALSE;
  echoime::KeyEvent ke;
  GetKeyboardState(key_state_);
  if (!echoime::ConvertWinKeyEvent(static_cast<UINT>(wParam), lParam, key_state_, ke)) {
    return;
  }

  // 非组合态按下键时，若尚未拿到当前输入框的前后文，尝试一次只读同步会话读取（宿主拒绝时自动回退）
  if (pContext && !composition_ && !has_cached_surrounding_ && (ke.mask & (1 << 30)) == 0) {
    auto* ses = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::QuerySurrounding);
    HRESULT hr = S_OK;
    pContext->RequestEditSession(client_id_, ses, TF_ES_SYNC | TF_ES_READ, &hr);
    ses->Release();
  }

  bool prev_ascii = ipc_.is_ascii_mode();
  bool is_password = IsPasswordEditControl(GetFocus());
  bool send_surrounding = !is_password && !composition_ && has_cached_surrounding_;
  echoime::IpcKeyReply reply = ipc_.ProcessKey(
      ke.keycode, ke.mask, send_surrounding, cached_left_ctx_, cached_right_ctx_, is_password);
  if (!reply.ok) {
    return;
  }
  *pfEaten = reply.eaten ? TRUE : FALSE;

  if (!reply.commit.empty() || reply.is_composing || composition_) {
    auto* es = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::ApplyReply);
    es->reply = std::move(reply);
    HRESULT hr = S_OK;
    pContext->RequestEditSession(client_id_, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hr);
    es->Release();
  }
  if (reply.is_composing || reply.is_ascii_mode != prev_ascii) {
    RequestUpdateCaret(pContext);
  }
  if (reply.is_ascii_mode != prev_ascii) {
    NotifyLangBarUpdate();
  }
}

STDMETHODIMP EchoImeTsf::OnTestKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  test_key_up_pending_ = false;
  if (test_key_down_pending_) {
    *pfEaten = TRUE;
    return S_OK;
  }
  ProcessKey(pContext, wParam, lParam, pfEaten);
  if (*pfEaten) test_key_down_pending_ = true;
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnKeyDown(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  test_key_up_pending_ = false;
  if (test_key_down_pending_) {
    test_key_down_pending_ = false;
    *pfEaten = TRUE;
  } else {
    ProcessKey(pContext, wParam, lParam, pfEaten);
  }
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnTestKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  test_key_down_pending_ = false;
  if (test_key_up_pending_) {
    *pfEaten = TRUE;
    return S_OK;
  }
  ProcessKey(pContext, wParam, lParam, pfEaten);
  if (*pfEaten) test_key_up_pending_ = true;
  return S_OK;
}

STDMETHODIMP EchoImeTsf::OnKeyUp(ITfContext* pContext, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) {
  test_key_down_pending_ = false;
  if (test_key_up_pending_) {
    test_key_up_pending_ = false;
    *pfEaten = TRUE;
  } else {
    ProcessKey(pContext, wParam, lParam, pfEaten);
  }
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
  cached_left_ctx_.clear();
  cached_right_ctx_.clear();
  has_cached_surrounding_ = false;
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
  // 1. 有提交文本时先写入并结束旧组合
  if (!reply.commit.empty()) {
    if (composition_) {
      ComPtr<ITfRange> range;
      if (composition_->GetRange(range.Put()) == S_OK && range) {
        range->SetText(ec, 0, reply.commit.c_str(), static_cast<LONG>(reply.commit.size()));
        range->Collapse(ec, TF_ANCHOR_END);
        TF_SELECTION sel{};
        sel.range = range.Get();
        sel.style.ase = TF_AE_NONE;
        sel.style.fInterimChar = FALSE;
        ctx->SetSelection(ec, 1, &sel);
      }
      ComPtr<ITfComposition> old = composition_;
      composition_.Release();
      old->EndComposition(ec);
    } else {
      ComPtr<ITfInsertAtSelection> ias;
      if (SUCCEEDED(ctx->QueryInterface(IID_ITfInsertAtSelection, reinterpret_cast<void**>(ias.Put())))) {
        ComPtr<ITfRange> range;
        if (SUCCEEDED(ias->InsertTextAtSelection(ec, 0, reply.commit.c_str(),
                                                 static_cast<LONG>(reply.commit.size()), range.Put())) &&
            range) {
          range->Collapse(ec, TF_ANCHOR_END);
          TF_SELECTION sel{};
          sel.range = range.Get();
          sel.style.ase = TF_AE_NONE;
          sel.style.fInterimChar = FALSE;
          ctx->SetSelection(ec, 1, &sel);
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
        range->SetText(ec, 0, reply.preedit.c_str(), static_cast<LONG>(reply.preedit.size()));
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
        range->Collapse(ec, TF_ANCHOR_END);
        TF_SELECTION sel{};
        sel.range = range.Get();
        sel.style.ase = TF_AE_NONE;
        sel.style.fInterimChar = FALSE;
        ctx->SetSelection(ec, 1, &sel);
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
    range->SetText(ec, 0, L"", 0);
  }
  if (composition_.Get() == comp) {
    composition_.Release();
  }
  comp->EndComposition(ec);
}

void EchoImeTsf::AbortComposition(ITfContext* pContext) {
  if (!composition_ || !pContext) return;
  auto* es = new LambdaEditSession(this, pContext, LambdaEditSession::Mode::EndComp);
  es->comp = composition_;
  es->clear_text = true;
  HRESULT hr = S_OK;
  pContext->RequestEditSession(client_id_, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hr);
  es->Release();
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
        POINT pt{};
        bool has_caret = GetCaretPos(&pt) != FALSE;
        int dx = fg_rc.left - rc.left + (has_caret ? pt.x : 0);
        int dy = fg_rc.top - rc.top + (has_caret ? pt.y : 0);
        OffsetRect(&rc, dx, dy);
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
  if (IsPasswordEditControl(GetFocus())) {
    cached_left_ctx_.clear();
    cached_right_ctx_.clear();
    has_cached_surrounding_ = true;
    return;
  }
  ComPtr<ITfRange> anchor;
  if (composition_ && composition_->GetRange(anchor.Put()) == S_OK && anchor) {
    // 使用当前组合区间作为锚点
  } else {
    TF_SELECTION sel{};
    ULONG fetched = 0;
    if (ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched) != S_OK || fetched != 1 ||
        !sel.range) {
      return;
    }
    anchor.Attach(sel.range);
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
    std::wstring clean;
    clean.reserve(got);
    for (ULONG i = 0; i < got; ++i) {
      if (wbuf[i] != 0xFFFC && wbuf[i] != L'\0') {
        clean.push_back(wbuf[i]);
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
    if (ok_l) cached_left_ctx_ = std::move(left);
    if (ok_r) cached_right_ctx_ = std::move(right);
    has_cached_surrounding_ = true;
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
