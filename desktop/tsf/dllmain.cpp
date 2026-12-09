/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#include "echoime_guids.h"
#include "tsf_service.h"

const CLSID CLSID_EchoImeTextService = {
    0xe7b4a912, 0x3c8e, 0x4f21, {0x9a, 0x5d, 0x6e, 0x1f, 0x8c, 0x2b, 0x4d, 0x10}};
const GUID GUID_EchoImeProfile = {
    0x4a2d8e65, 0x7b19, 0x4c3a, {0x8e, 0x0f, 0x1d, 0x9c, 0x5b, 0x7a, 0x3e, 0x21}};
const GUID GUID_EchoImeLangBarButton = {
    0x9c6e1f40, 0x2d8b, 0x4a73, {0xb5, 0xe2, 0x8f, 0x4a, 0x6c, 0x1d, 0x9e, 0x32}};
const GUID GUID_EchoImeDisplayAttributeInput = {
    0x3f8b5d27, 0x6e41, 0x49c2, {0xa1, 0xf8, 0x7c, 0x3e, 0x2d, 0x9b, 0x6a, 0x43}};

HINSTANCE g_hInst = nullptr;
LONG g_cRefDll = 0;

void DllAddRef() { InterlockedIncrement(&g_cRefDll); }
void DllRelease() { InterlockedDecrement(&g_cRefDll); }

namespace {

class EchoClassFactory : public IClassFactory {
 public:
  STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_IClassFactory)) {
      *ppv = static_cast<IClassFactory*>(this);
      AddRef();
      return S_OK;
    }
    return E_NOINTERFACE;
  }
  STDMETHODIMP_(ULONG) AddRef() override {
    DllAddRef();
    return 2;
  }
  STDMETHODIMP_(ULONG) Release() override {
    DllRelease();
    return 1;
  }
  STDMETHODIMP CreateInstance(IUnknown* pUnkOuter, REFIID riid, void** ppv) override {
    if (!ppv) return E_INVALIDARG;
    *ppv = nullptr;
    if (pUnkOuter) return CLASS_E_NOAGGREGATION;
    auto* svc = new EchoImeTsf();
    HRESULT hr = svc->QueryInterface(riid, ppv);
    svc->Release();
    return hr;
  }
  STDMETHODIMP LockServer(BOOL fLock) override {
    if (fLock) DllAddRef();
    else DllRelease();
    return S_OK;
  }
};

EchoClassFactory g_factory;

}  // namespace

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID) {
  if (reason == DLL_PROCESS_ATTACH) {
    g_hInst = hinst;
    DisableThreadLibraryCalls(hinst);
  }
  return TRUE;
}

extern "C" HRESULT STDAPICALLTYPE DllGetClassObject(REFCLSID rclsid, REFIID riid, void** ppv) {
  if (!IsEqualCLSID(rclsid, CLSID_EchoImeTextService)) {
    if (ppv) *ppv = nullptr;
    return CLASS_E_CLASSNOTAVAILABLE;
  }
  return g_factory.QueryInterface(riid, ppv);
}

extern "C" HRESULT STDAPICALLTYPE DllCanUnloadNow(void) {
  return (g_cRefDll <= 0) ? S_OK : S_FALSE;
}
