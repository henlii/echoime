/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#pragma once

#include <windows.h>
#include <cstdint>
#include <string>

namespace echoime {

struct IpcKeyReply {
  bool ok = false;
  bool eaten = false;
  bool is_composing = false;
  bool is_ascii_mode = false;
  int32_t cursor_delta = 0;
  uint32_t delete_before = 0;
  bool delete_next = false;
  std::wstring commit;
  std::wstring preedit;
  size_t caret_pos = 0;
};

class IpcClient {
 public:
  IpcClient();
  ~IpcClient();

  bool EnsureConnected();
  void Disconnect();
  bool StartSession(const std::string& app_name);
  void EndSession();

  IpcKeyReply ProcessKey(int32_t keycode,
                         int32_t mask,
                         bool has_surrounding = false,
                         const std::string& left_context = "",
                         const std::string& right_context = "",
                         bool no_learn = false);
  IpcKeyReply CommitComposition();
  IpcKeyReply ClearComposition();
  bool FocusIn(bool inline_preedit);
  void FocusOut();
  void UpdateCaret(const RECT& rc);
  bool SetOption(const std::string& option, bool value);
  bool ToggleOption(const std::string& option);
  bool ShowContextMenu(int32_t x, int32_t y);

  uint64_t session_id() const { return session_id_; }
  bool is_ascii_mode() const { return is_ascii_mode_; }

 private:
  bool SendAndRecvOnce(const std::string& req_json, std::string& resp_json,
                       bool* wrote_request = nullptr);
  bool ReconnectSession();
  template <typename BuildReq>
  bool SendWithSessionRetry(BuildReq&& build_req, std::string& resp_json);
  bool TryLaunchServer();
  std::wstring PipeName() const;

  HANDLE pipe_ = INVALID_HANDLE_VALUE;
  HANDLE io_event_ = nullptr;
  uint64_t session_id_ = 0;
  bool is_ascii_mode_ = false;
  std::string app_name_;
  bool has_focus_in_ = false;
  bool inline_preedit_ = true;
  ULONGLONG last_launch_attempt_ms_ = 0;
};

std::wstring Utf8ToWide(const std::string& s);
std::string WideToUtf8(const std::wstring& w);

}  // namespace echoime
