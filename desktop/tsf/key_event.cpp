/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 按键映射参考 rime/weasel WeaselTSF/KeyEvent.cpp（GPL-3.0）。
 */
#include "key_event.h"
#include <cstring>

namespace echoime {

static int32_t TranslateSpecialVKey(UINT vkey, UINT scan_code, bool is_extended) {
  switch (vkey) {
    case VK_BACK: return 0xff08;
    case VK_TAB: return 0xff09;
    case VK_CLEAR: return 0xff0b;
    case VK_RETURN: return is_extended ? 0xff8d : 0xff0d;
    case VK_SHIFT: return (scan_code == 0x36) ? 0xffe2 : 0xffe1;
    case VK_LSHIFT: return 0xffe1;
    case VK_RSHIFT: return 0xffe2;
    case VK_CONTROL: return is_extended ? 0xffe4 : 0xffe3;
    case VK_LCONTROL: return 0xffe3;
    case VK_RCONTROL: return 0xffe4;
    case VK_MENU: return is_extended ? 0xffea : 0xffe9;
    case VK_LMENU: return 0xffe9;
    case VK_RMENU: return 0xffea;
    case VK_PAUSE: return 0xff13;
    case VK_CAPITAL: return 0xffe5;
    case VK_ESCAPE: return 0xff1b;
    case VK_SPACE: return 0x0020;
    case VK_PRIOR: return 0xff55;
    case VK_NEXT: return 0xff56;
    case VK_END: return 0xff57;
    case VK_HOME: return 0xff50;
    case VK_LEFT: return 0xff51;
    case VK_UP: return 0xff52;
    case VK_RIGHT: return 0xff53;
    case VK_DOWN: return 0xff54;
    case VK_INSERT: return 0xff63;
    case VK_DELETE: return 0xffff;
    case VK_NUMPAD0: return 0xffb0;
    case VK_NUMPAD1: return 0xffb1;
    case VK_NUMPAD2: return 0xffb2;
    case VK_NUMPAD3: return 0xffb3;
    case VK_NUMPAD4: return 0xffb4;
    case VK_NUMPAD5: return 0xffb5;
    case VK_NUMPAD6: return 0xffb6;
    case VK_NUMPAD7: return 0xffb7;
    case VK_NUMPAD8: return 0xffb8;
    case VK_NUMPAD9: return 0xffb9;
    case VK_MULTIPLY: return 0xffaa;
    case VK_ADD: return 0xffab;
    case VK_SUBTRACT: return 0xffad;
    case VK_DECIMAL: return 0xffae;
    case VK_DIVIDE: return 0xffaf;
    case VK_F1: return 0xffbe;
    case VK_F2: return 0xffbf;
    case VK_F3: return 0xffc0;
    case VK_F4: return 0xffc1;
    case VK_F5: return 0xffc2;
    case VK_F6: return 0xffc3;
    case VK_F7: return 0xffc4;
    case VK_F8: return 0xffc5;
    case VK_F9: return 0xffc6;
    case VK_F10: return 0xffc7;
    case VK_F11: return 0xffc8;
    case VK_F12: return 0xffc9;
    default: return 0;
  }
}

bool ConvertWinKeyEvent(UINT vkey, LPARAM lparam, const BYTE key_state[256], KeyEvent& out) {
  const UINT scan_code = static_cast<UINT>((lparam >> 16) & 0xff);
  const bool is_extended = ((lparam >> 24) & 1) != 0;
  const bool is_key_up = ((lparam >> 31) & 1) != 0;

  out.mask = 0;
  if (key_state[VK_SHIFT] & 0x80) out.mask |= kShiftMask;
  if (key_state[VK_CAPITAL] & 0x01) out.mask |= kLockMask;
  if (key_state[VK_CONTROL] & 0x80) out.mask |= kControlMask;
  if (key_state[VK_MENU] & 0x80) out.mask |= kAltMask;
  if (is_key_up) out.mask |= kReleaseMask;

  if (vkey == VK_CAPITAL && !is_key_up) {
    out.mask ^= kLockMask;
  }

  int32_t special = TranslateSpecialVKey(vkey, scan_code, is_extended);
  if (special != 0) {
    out.keycode = special;
    return true;
  }

  BYTE table[256];
  std::memcpy(table, key_state, sizeof(table));
  table[VK_CONTROL] = 0;
  table[VK_MENU] = 0;
  WCHAR buf[8] = {0};
  // wFlags = 0x4: 不修改内核死键状态（Windows 10 1607+）
  int ret = ToUnicodeEx(vkey, scan_code, table, buf, 8, 0x4, nullptr);
  if (ret == 1) {
    out.keycode = static_cast<int32_t>(buf[0]);
    return true;
  }
  out.keycode = 0;
  return false;
}

}  // namespace echoime
