/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 按键映射参考 rime/weasel WeaselTSF/KeyEvent.cpp（GPL-3.0）。
 */
#pragma once

#include <windows.h>
#include <cstdint>

namespace echoime {

constexpr int32_t kShiftMask = 1 << 0;
constexpr int32_t kLockMask = 1 << 1;
constexpr int32_t kControlMask = 1 << 2;
constexpr int32_t kAltMask = 1 << 3;
constexpr int32_t kReleaseMask = 1 << 30;

struct KeyEvent {
  int32_t keycode = 0;
  int32_t mask = 0;
};

bool ConvertWinKeyEvent(UINT vkey, LPARAM lparam, const BYTE key_state[256], KeyEvent& out);

}  // namespace echoime
