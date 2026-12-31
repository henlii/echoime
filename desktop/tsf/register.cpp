/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#include "com_ptr.h"
#include "echoime_guids.h"
#include "tsf_mingw_compat.h"
#include <cwchar>

// 不注册 kEchoCatTipCapSecureMode（本服务依赖用户态命名管道服务端，不接入锁屏/UAC 安全桌面）
static const GUID kCategories[] = {
    GUID_TFCAT_TIP_KEYBOARD,
    kEchoCatTipCapUiElementEnabled,
    kEchoCatTipCapInputModeCompartment,
    kEchoCatTipCapComless,
    kEchoCatTipCapImmersiveSupport,
    kEchoCatTipCapSystraySupport,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
};

static void GuidToBracedW(REFGUID g, WCHAR out[40]) {
  std::swprintf(out, 40,
                L"{%08lX-%04X-%04X-%02X%02X-%02X%02X%02X%02X%02X%02X}",
                g.Data1, g.Data2, g.Data3,
                g.Data4[0], g.Data4[1], g.Data4[2], g.Data4[3],
                g.Data4[4], g.Data4[5], g.Data4[6], g.Data4[7]);
}

extern "C" HRESULT STDAPICALLTYPE DllRegisterServer(void) {
  WCHAR clsid_str[40];
  GuidToBracedW(CLSID_EchoImeTextService, clsid_str);

  WCHAR dll_path[MAX_PATH] = {0};
  DWORD dll_len = GetModuleFileNameW(g_hInst, dll_path, MAX_PATH);
  if (dll_len == 0 || dll_len >= MAX_PATH) return E_FAIL;

  WCHAR key_path[128];
  std::swprintf(key_path, 128, L"CLSID\\%ls", clsid_str);

  HKEY hkey = nullptr;
  LONG rc = RegCreateKeyExW(HKEY_CLASSES_ROOT, key_path, 0, nullptr, REG_OPTION_NON_VOLATILE,
                            KEY_WRITE, nullptr, &hkey, nullptr);
  if (rc != ERROR_SUCCESS) {
    return (rc == ERROR_ACCESS_DENIED) ? E_ACCESSDENIED : HRESULT_FROM_WIN32(rc);
  }
  rc = RegSetValueExW(hkey, nullptr, 0, REG_SZ,
                      reinterpret_cast<const BYTE*>(ECHOIME_DISPLAY_NAME),
                      static_cast<DWORD>((wcslen(ECHOIME_DISPLAY_NAME) + 1) * sizeof(WCHAR)));
  if (rc != ERROR_SUCCESS) {
    RegCloseKey(hkey);
    return HRESULT_FROM_WIN32(rc);
  }

  HKEY hsub = nullptr;
  rc = RegCreateKeyExW(hkey, L"InprocServer32", 0, nullptr, REG_OPTION_NON_VOLATILE,
                       KEY_WRITE, nullptr, &hsub, nullptr);
  if (rc != ERROR_SUCCESS) {
    RegCloseKey(hkey);
    return HRESULT_FROM_WIN32(rc);
  }
  rc = RegSetValueExW(hsub, nullptr, 0, REG_SZ,
                      reinterpret_cast<const BYTE*>(dll_path),
                      static_cast<DWORD>((dll_len + 1) * sizeof(WCHAR)));
  if (rc == ERROR_SUCCESS) {
    const WCHAR* model = L"Apartment";
    rc = RegSetValueExW(hsub, L"ThreadingModel", 0, REG_SZ,
                        reinterpret_cast<const BYTE*>(model),
                        static_cast<DWORD>((wcslen(model) + 1) * sizeof(WCHAR)));
  }
  RegCloseKey(hsub);
  RegCloseKey(hkey);
  if (rc != ERROR_SUCCESS) {
    return HRESULT_FROM_WIN32(rc);
  }

  HRESULT hr_co = CoInitialize(nullptr);
  HRESULT hr = S_OK;
  {
    ComPtr<ITfInputProcessorProfileMgr> mgr;
    hr = CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                          IID_ITfInputProcessorProfileMgr, reinterpret_cast<void**>(mgr.Put()));
    if (SUCCEEDED(hr) && mgr) {
      hr = mgr->RegisterProfile(
          CLSID_EchoImeTextService, ECHOIME_LANGID_HANS, GUID_EchoImeProfile,
          ECHOIME_DISPLAY_NAME, static_cast<ULONG>(wcslen(ECHOIME_DISPLAY_NAME)),
          dll_path, dll_len, 0, nullptr, 0, TRUE, 0);
    }
    if (SUCCEEDED(hr)) {
      ComPtr<ITfCategoryMgr> cat;
      hr = CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                            IID_ITfCategoryMgr, reinterpret_cast<void**>(cat.Put()));
      if (SUCCEEDED(hr) && cat) {
        // 清理旧版可能注册过的 SecureMode 分类
        (void)cat->UnregisterCategory(CLSID_EchoImeTextService, kEchoCatTipCapSecureMode,
                                      CLSID_EchoImeTextService);
        for (const auto& g : kCategories) {
          HRESULT cat_hr = cat->RegisterCategory(CLSID_EchoImeTextService, g,
                                                 CLSID_EchoImeTextService);
          if (FAILED(cat_hr)) {
            hr = cat_hr;
            break;
          }
        }
      }
    }
  }
  if (SUCCEEDED(hr_co)) CoUninitialize();
  return hr;
}

extern "C" HRESULT STDAPICALLTYPE DllUnregisterServer(void) {
  HRESULT hr_co = CoInitialize(nullptr);
  {
    ComPtr<ITfInputProcessorProfileMgr> mgr;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_ITfInputProcessorProfileMgr,
                                   reinterpret_cast<void**>(mgr.Put()))) &&
        mgr) {
      mgr->UnregisterProfile(CLSID_EchoImeTextService, ECHOIME_LANGID_HANS, GUID_EchoImeProfile, 0);
    }
    ComPtr<ITfCategoryMgr> cat;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_ITfCategoryMgr, reinterpret_cast<void**>(cat.Put()))) &&
        cat) {
      (void)cat->UnregisterCategory(CLSID_EchoImeTextService, kEchoCatTipCapSecureMode,
                                    CLSID_EchoImeTextService);
      for (const auto& g : kCategories) {
        cat->UnregisterCategory(CLSID_EchoImeTextService, g, CLSID_EchoImeTextService);
      }
    }
  }
  if (SUCCEEDED(hr_co)) CoUninitialize();

  WCHAR clsid_str[40];
  GuidToBracedW(CLSID_EchoImeTextService, clsid_str);
  WCHAR key_path[128];
  std::swprintf(key_path, 128, L"CLSID\\%ls", clsid_str);
  LONG rc = RegDeleteTreeW(HKEY_CLASSES_ROOT, key_path);
  if (rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND && rc != ERROR_PATH_NOT_FOUND) {
    return HRESULT_FROM_WIN32(rc);
  }
  return S_OK;
}
