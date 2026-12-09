/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * Windows 10/11 任务栏现代中/英输入法指示器（GUID_LBI_INPUTMODE）：
 * - 左键：实时切换中/英文并更新钴蓝「中」/石板灰「英」图标
 * - 右键：通过命名管道唤起 EchoIME 唯一统一 Direct2D 圆角菜单
 */
#include "tsf_service.h"

class EchoLangBarButton : public ITfLangBarItemButton, public ITfSource {
 public:
  explicit EchoLangBarButton(EchoImeTsf* svc) : svc_(svc) {
    svc_->AddRef();
    info_.clsidService = CLSID_EchoImeTextService;
    info_.guidItem = kEchoGuidLbiInputMode;
    info_.dwStyle = TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY;
    info_.ulSort = 0;
    lstrcpynW(info_.szDescription, ECHOIME_DISPLAY_NAME, TF_LBI_DESC_MAXLEN);
  }
  virtual ~EchoLangBarButton() { svc_->Release(); }

  void NotifyUpdate() {
    if (sink_) {
      sink_->OnUpdate(TF_LBI_ICON | TF_LBI_TOOLTIP | TF_LBI_TEXT);
    }
  }

  STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfLangBarItem) ||
        IsEqualIID(riid, IID_ITfLangBarItemButton)) {
      *ppv = static_cast<ITfLangBarItemButton*>(this);
    } else if (IsEqualIID(riid, IID_ITfSource)) {
      *ppv = static_cast<ITfSource*>(this);
    } else {
      return E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
  }
  STDMETHODIMP_(ULONG) AddRef() override { return InterlockedIncrement(&ref_); }
  STDMETHODIMP_(ULONG) Release() override {
    LONG r = InterlockedDecrement(&ref_);
    if (r == 0) delete this;
    return r;
  }

  STDMETHODIMP GetInfo(TF_LANGBARITEMINFO* pInfo) override {
    if (!pInfo) return E_INVALIDARG;
    *pInfo = info_;
    return S_OK;
  }
  STDMETHODIMP GetStatus(DWORD* pdwStatus) override {
    if (!pdwStatus) return E_INVALIDARG;
    *pdwStatus = 0;
    return S_OK;
  }
  STDMETHODIMP Show(BOOL) override { return E_NOTIMPL; }
  STDMETHODIMP GetTooltipString(BSTR* pbstrToolTip) override {
    if (!pbstrToolTip) return E_INVALIDARG;
    *pbstrToolTip = SysAllocString(svc_->IsAsciiMode() ? L"EchoIME 输入法（英文）"
                                                       : L"EchoIME 输入法（中文）");
    return *pbstrToolTip ? S_OK : E_OUTOFMEMORY;
  }
  STDMETHODIMP OnClick(TfLBIClick click, POINT pt, const RECT* prcArea) override {
    if (click == TF_LBI_CLK_LEFT) {
      svc_->ToggleAsciiMode();
    } else if (click == TF_LBI_CLK_RIGHT) {
      int32_t x = pt.x;
      int32_t y = pt.y;
      if (x == 0 && y == 0) {
        if (prcArea && (prcArea->left != 0 || prcArea->top != 0)) {
          x = (prcArea->left + prcArea->right) / 2;
          y = prcArea->top;
        } else {
          POINT cur{};
          GetCursorPos(&cur);
          x = cur.x;
          y = cur.y;
        }
      }
      svc_->ShowContextMenu(x, y);
    }
    return S_OK;
  }
  STDMETHODIMP InitMenu(ITfMenu*) override {
    // 兼容部分 Win11 Shell 右键任务栏指示器时直接触发 InitMenu 的路径
    POINT cur{};
    GetCursorPos(&cur);
    svc_->ShowContextMenu(cur.x, cur.y);
    return E_NOTIMPL;
  }
  STDMETHODIMP OnMenuSelect(UINT) override { return E_NOTIMPL; }
  STDMETHODIMP GetIcon(HICON* phIcon) override {
    if (!phIcon) return E_INVALIDARG;
    UINT res_id = svc_->IsAsciiMode() ? IDI_MODE_EN : IDI_MODE_ZH;
    int cx = GetSystemMetrics(SM_CXSMICON);
    int cy = GetSystemMetrics(SM_CYSMICON);
    if (cx <= 0) cx = 16;
    if (cy <= 0) cy = 16;
    *phIcon = static_cast<HICON>(
        LoadImageW(g_hInst, MAKEINTRESOURCEW(res_id), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR));
    return *phIcon ? S_OK : E_FAIL;
  }
  STDMETHODIMP GetText(BSTR* pbstrText) override {
    if (!pbstrText) return E_INVALIDARG;
    *pbstrText = SysAllocString(svc_->IsAsciiMode() ? L"英" : L"中");
    return *pbstrText ? S_OK : E_OUTOFMEMORY;
  }

  STDMETHODIMP AdviseSink(REFIID riid, IUnknown* punk, DWORD* pdwCookie) override {
    if (!IsEqualIID(riid, IID_ITfLangBarItemSink) || !punk || !pdwCookie) return E_INVALIDARG;
    if (sink_) return CONNECT_E_ADVISELIMIT;
    if (FAILED(punk->QueryInterface(IID_ITfLangBarItemSink, reinterpret_cast<void**>(sink_.Put()))))
      return E_NOINTERFACE;
    *pdwCookie = 1;
    return S_OK;
  }
  STDMETHODIMP UnadviseSink(DWORD dwCookie) override {
    if (dwCookie != 1 || !sink_) return CONNECT_E_NOCONNECTION;
    sink_.Release();
    return S_OK;
  }

 private:
  LONG ref_ = 1;
  EchoImeTsf* svc_;
  TF_LANGBARITEMINFO info_{};
  ComPtr<ITfLangBarItemSink> sink_;
};

bool EchoImeTsf::InitLangBarButton() {
  ComPtr<ITfLangBarItemMgr> mgr;
  if (FAILED(thread_mgr_->QueryInterface(IID_ITfLangBarItemMgr, reinterpret_cast<void**>(mgr.Put()))))
    return false;
  auto* btn = new EchoLangBarButton(this);
  lang_bar_btn_raw_ = btn;
  lang_bar_btn_.Attach(static_cast<ITfLangBarItem*>(btn));
  if (FAILED(mgr->AddItem(lang_bar_btn_.Get()))) {
    lang_bar_btn_raw_ = nullptr;
    lang_bar_btn_.Release();
    return false;
  }
  return true;
}

void EchoImeTsf::UninitLangBarButton() {
  if (lang_bar_btn_ && thread_mgr_) {
    ComPtr<ITfLangBarItemMgr> mgr;
    if (SUCCEEDED(thread_mgr_->QueryInterface(IID_ITfLangBarItemMgr, reinterpret_cast<void**>(mgr.Put())))) {
      mgr->RemoveItem(lang_bar_btn_.Get());
    }
  }
  lang_bar_btn_raw_ = nullptr;
  lang_bar_btn_.Release();
}

void EchoImeTsf::NotifyLangBarUpdate() {
  if (lang_bar_btn_raw_) {
    lang_bar_btn_raw_->NotifyUpdate();
  }
}
