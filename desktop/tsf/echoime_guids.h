/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#pragma once

#include <windows.h>
#include <guiddef.h>

#define ECHOIME_DISPLAY_NAME L"EchoIME 输入法"
#define ECHOIME_REG_KEY L"Software\\EchoIME\\IME"
#define ECHOIME_PIPE_SUFFIX L"EchoIME_v1"
#define ECHOIME_LANGID_HANS MAKELANGID(LANG_CHINESE, SUBLANG_CHINESE_SIMPLIFIED)
#define IDI_ECHOIME 101
#define IDI_MODE_ZH 102
#define IDI_MODE_EN 103

// 独立 EchoIME TSF GUID，与原版小狼毫不冲突
// {E7B4A912-3C8E-4F21-9A5D-6E1F8C2B4D10}
extern const CLSID CLSID_EchoImeTextService;
// {4A2D8E65-7B19-4C3A-8E0F-1D9C5B7A3E21}
extern const GUID GUID_EchoImeProfile;
// {9C6E1F40-2D8B-4A73-B5E2-8F4A6C1D9E32}
extern const GUID GUID_EchoImeLangBarButton;
// {3F8B5D27-6E41-49C2-A1F8-7C3E2D9B6A43}
extern const GUID GUID_EchoImeDisplayAttributeInput;

extern HINSTANCE g_hInst;
extern LONG g_cRefDll;

void DllAddRef();
void DllRelease();
