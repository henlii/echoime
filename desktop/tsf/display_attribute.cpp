/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#include "tsf_service.h"

namespace {

class EchoDisplayAttributeInfo : public ITfDisplayAttributeInfo {
 public:
  virtual ~EchoDisplayAttributeInfo() = default;
  STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfDisplayAttributeInfo)) {
      *ppv = static_cast<ITfDisplayAttributeInfo*>(this);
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

  STDMETHODIMP GetGUID(GUID* pguid) override {
    if (!pguid) return E_INVALIDARG;
    *pguid = GUID_EchoImeDisplayAttributeInput;
    return S_OK;
  }
  STDMETHODIMP GetDescription(BSTR* pbstrDesc) override {
    if (!pbstrDesc) return E_INVALIDARG;
    *pbstrDesc = SysAllocString(L"EchoIME Composing Input");
    return *pbstrDesc ? S_OK : E_OUTOFMEMORY;
  }
  STDMETHODIMP GetAttributeInfo(TF_DISPLAYATTRIBUTE* pda) override {
    if (!pda) return E_INVALIDARG;
    pda->crText.type = TF_CT_NONE;
    pda->crBk.type = TF_CT_NONE;
    pda->lsStyle = TF_LS_DOT;
    pda->fBoldLine = FALSE;
    pda->crLine.type = TF_CT_NONE;
    pda->bAttr = TF_ATTR_INPUT;
    return S_OK;
  }
  STDMETHODIMP SetAttributeInfo(const TF_DISPLAYATTRIBUTE*) override { return E_NOTIMPL; }
  STDMETHODIMP Reset() override { return S_OK; }

 private:
  LONG ref_ = 1;
};

class EchoEnumDisplayAttributeInfo : public IEnumTfDisplayAttributeInfo {
 public:
  virtual ~EchoEnumDisplayAttributeInfo() = default;
  STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_IEnumTfDisplayAttributeInfo)) {
      *ppv = static_cast<IEnumTfDisplayAttributeInfo*>(this);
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

  STDMETHODIMP Clone(IEnumTfDisplayAttributeInfo** ppEnum) override {
    if (!ppEnum) return E_INVALIDARG;
    auto* c = new EchoEnumDisplayAttributeInfo();
    c->idx_ = idx_;
    *ppEnum = c;
    return S_OK;
  }
  STDMETHODIMP Next(ULONG ulCount, ITfDisplayAttributeInfo** rgInfo, ULONG* pcFetched) override {
    if (pcFetched) *pcFetched = 0;
    if (ulCount > 1 && !pcFetched) return E_INVALIDARG;
    if (ulCount == 0) return S_OK;
    if (!rgInfo) return E_INVALIDARG;
    ULONG fetched = 0;
    if (idx_ == 0) {
      rgInfo[0] = new EchoDisplayAttributeInfo();
      idx_ = 1;
      fetched = 1;
    }
    if (pcFetched) *pcFetched = fetched;
    return (fetched == ulCount) ? S_OK : S_FALSE;
  }
  STDMETHODIMP Reset() override {
    idx_ = 0;
    return S_OK;
  }
  STDMETHODIMP Skip(ULONG ulCount) override {
    if (ulCount == 0) return S_OK;
    if (idx_ == 0) {
      idx_ = 1;
      return (ulCount == 1) ? S_OK : S_FALSE;
    }
    return S_FALSE;
  }

 private:
  LONG ref_ = 1;
  int idx_ = 0;
};

}  // namespace

STDMETHODIMP EchoImeTsf::EnumDisplayAttributeInfo(IEnumTfDisplayAttributeInfo** ppEnum) {
  if (!ppEnum) return E_INVALIDARG;
  *ppEnum = new EchoEnumDisplayAttributeInfo();
  return S_OK;
}

STDMETHODIMP EchoImeTsf::GetDisplayAttributeInfo(REFGUID guidInfo, ITfDisplayAttributeInfo** ppInfo) {
  if (!ppInfo) return E_INVALIDARG;
  *ppInfo = nullptr;
  if (IsEqualGUID(guidInfo, GUID_EchoImeDisplayAttributeInput)) {
    *ppInfo = new EchoDisplayAttributeInfo();
    return S_OK;
  }
  return E_INVALIDARG;
}
