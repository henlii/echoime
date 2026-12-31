/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#include "ipc_client.h"
#include "echoime_guids.h"
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace echoime {

static constexpr uint32_t kMaxFrameBytes = 256 * 1024;
static constexpr DWORD kPipeIoTimeoutMs = 250;

static void AppendUtf8CodePoint(std::string& out, uint32_t cp) {
  if (cp < 0x80) {
    out.push_back(static_cast<char>(cp));
  } else if (cp < 0x800) {
    out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
    out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
  } else if (cp < 0x10000) {
    out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
    out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
    out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
  } else if (cp <= 0x10FFFF) {
    out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
    out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
    out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
    out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
  }
}

static bool ParseHex4(const std::string& json, size_t pos, unsigned int& out) {
  if (pos + 4 > json.size()) return false;
  char hex[5] = {json[pos], json[pos + 1], json[pos + 2], json[pos + 3], '\0'};
  for (int i = 0; i < 4; ++i) {
    unsigned char h = static_cast<unsigned char>(hex[i]);
    bool is_hex = (h >= '0' && h <= '9') || (h >= 'a' && h <= 'f') || (h >= 'A' && h <= 'F');
    if (!is_hex) return false;
  }
  return std::sscanf(hex, "%4x", &out) == 1;
}

std::wstring Utf8ToWide(const std::string& s) {
  if (s.empty()) return {};
  int len = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
  if (len <= 0) return {};
  std::wstring out(static_cast<size_t>(len), L'\0');
  MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), &out[0], len);
  return out;
}

std::string WideToUtf8(const std::wstring& w) {
  if (w.empty()) return {};
  int len = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
  if (len <= 0) return {};
  std::string out(static_cast<size_t>(len), '\0');
  WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), &out[0], len, nullptr, nullptr);
  return out;
}

static std::string EscapeJson(const std::string& s) {
  std::string out;
  out.reserve(s.size() + 8);
  for (unsigned char c : s) {
    switch (c) {
      case '"': out += "\\\""; break;
      case '\\': out += "\\\\"; break;
      case '\n': out += "\\n"; break;
      case '\r': out += "\\r"; break;
      case '\t': out += "\\t"; break;
      default:
        if (c >= 0x20) out.push_back(static_cast<char>(c));
        break;
    }
  }
  return out;
}

// 轻量 JSON 字段提取（仅用于可信本地管道回包）
static bool FindJsonBool(const std::string& json, const char* key, bool& out) {
  std::string pat = std::string("\"") + key + "\":";
  size_t pos = json.find(pat);
  if (pos == std::string::npos) return false;
  pos += pat.size();
  while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t')) ++pos;
  if (json.compare(pos, 4, "true") == 0) {
    out = true;
    return true;
  }
  if (json.compare(pos, 5, "false") == 0) {
    out = false;
    return true;
  }
  return false;
}

static bool FindJsonUint64(const std::string& json, const char* key, uint64_t& out) {
  std::string pat = std::string("\"") + key + "\":";
  size_t pos = json.find(pat);
  if (pos == std::string::npos) return false;
  pos += pat.size();
  while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t')) ++pos;
  char* end = nullptr;
  unsigned long long v = std::strtoull(json.c_str() + pos, &end, 10);
  if (end == json.c_str() + pos) return false;
  out = static_cast<uint64_t>(v);
  return true;
}

static bool FindJsonInt32(const std::string& json, const char* key, int32_t& out) {
  std::string pat = std::string("\"") + key + "\":";
  size_t pos = json.find(pat);
  if (pos == std::string::npos) return false;
  pos += pat.size();
  while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t')) ++pos;
  char* end = nullptr;
  long v = std::strtol(json.c_str() + pos, &end, 10);
  if (end == json.c_str() + pos) return false;
  out = static_cast<int32_t>(v);
  return true;
}

static bool FindJsonString(const std::string& json, const char* key, std::string& out) {
  std::string pat = std::string("\"") + key + "\":";
  size_t pos = json.find(pat);
  if (pos == std::string::npos) return false;
  pos += pat.size();
  while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t')) ++pos;
  if (pos >= json.size() || json[pos] != '"') return false;
  ++pos;
  out.clear();
  while (pos < json.size()) {
    char c = json[pos++];
    if (c == '"') return true;
    if (c == '\\' && pos < json.size()) {
      char esc = json[pos++];
      switch (esc) {
        case '"': out.push_back('"'); break;
        case '\\': out.push_back('\\'); break;
        case '/': out.push_back('/'); break;
        case 'b': out.push_back('\b'); break;
        case 'f': out.push_back('\f'); break;
        case 'n': out.push_back('\n'); break;
        case 'r': out.push_back('\r'); break;
        case 't': out.push_back('\t'); break;
        case 'u': {
          unsigned int cp = 0;
          if (!ParseHex4(json, pos, cp)) return false;
          pos += 4;
          if (cp >= 0xD800 && cp <= 0xDBFF) {
            // UTF-16 代理对转 4 字节 UTF-8
            if (pos + 6 <= json.size() && json[pos] == '\\' && json[pos + 1] == 'u') {
              unsigned int lo = 0;
              if (ParseHex4(json, pos + 2, lo) && lo >= 0xDC00 && lo <= 0xDFFF) {
                pos += 6;
                uint32_t full = 0x10000u + (((cp - 0xD800u) << 10) | (lo - 0xDC00u));
                AppendUtf8CodePoint(out, full);
              }
            }
          } else if (cp >= 0xDC00 && cp <= 0xDFFF) {
            // 忽略孤立低代理
          } else {
            AppendUtf8CodePoint(out, cp);
          }
          break;
        }
        default: out.push_back(esc); break;
      }
    } else {
      out.push_back(c);
    }
  }
  return false;
}

static bool IsErrorResponse(const std::string& resp) {
  std::string type;
  return FindJsonString(resp, "type", type) && type == "error";
}

IpcClient::IpcClient() = default;

IpcClient::~IpcClient() {
  Disconnect();
  if (io_event_) {
    CloseHandle(io_event_);
    io_event_ = nullptr;
  }
}

std::wstring IpcClient::PipeName() const {
  WCHAR user[128] = {0};
  DWORD len = 128;
  if (!GetUserNameW(user, &len) || len == 0) {
    return std::wstring(L"\\\\.\\pipe\\default\\") + ECHOIME_PIPE_SUFFIX;
  }
  std::wstring clean;
  for (DWORD i = 0; i < len && user[i] != L'\0'; ++i) {
    WCHAR ch = user[i];
    if ((ch >= L'0' && ch <= L'9') || (ch >= L'A' && ch <= L'Z') ||
        (ch >= L'a' && ch <= L'z') || ch == L'_' || ch == L'-' || ch == L'.') {
      clean.push_back(ch);
    }
  }
  if (clean.empty()) clean = L"default";
  return L"\\\\.\\pipe\\" + clean + L"\\" + ECHOIME_PIPE_SUFFIX;
}

bool IpcClient::TryLaunchServer() {
  ULONGLONG now = GetTickCount64();
  if (now - last_launch_attempt_ms_ < 5000) return false;
  last_launch_attempt_ms_ = now;

  WCHAR exe_path[MAX_PATH] = {0};
  DWORD size = sizeof(exe_path);
  LONG rc = RegGetValueW(HKEY_CURRENT_USER, ECHOIME_REG_KEY, L"ServerExe",
                         RRF_RT_REG_SZ, nullptr, exe_path, &size);
  if (rc != ERROR_SUCCESS) {
    size = sizeof(exe_path);
    rc = RegGetValueW(HKEY_LOCAL_MACHINE, ECHOIME_REG_KEY, L"ServerExe",
                      RRF_RT_REG_SZ, nullptr, exe_path, &size);
  }
  if (rc != ERROR_SUCCESS || exe_path[0] == L'\0') return false;

  STARTUPINFOW si{};
  si.cb = sizeof(si);
  PROCESS_INFORMATION pi{};
  std::wstring cmd = std::wstring(L"\"") + exe_path + L"\"";
  if (CreateProcessW(exe_path, &cmd[0], nullptr, nullptr, FALSE,
                     CREATE_NO_WINDOW | DETACHED_PROCESS, nullptr, nullptr, &si, &pi)) {
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    // 异步拉起服务端，不在宿主 UI 线程阻塞等待
    return true;
  }
  return false;
}

bool IpcClient::EnsureConnected() {
  if (pipe_ != INVALID_HANDLE_VALUE) return true;
  if (!io_event_) {
    io_event_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!io_event_) return false;
  }
  std::wstring name = PipeName();
  for (int attempt = 0; attempt < 2; ++attempt) {
    HANDLE h = CreateFileW(name.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr,
                           OPEN_EXISTING, FILE_FLAG_OVERLAPPED, nullptr);
    if (h != INVALID_HANDLE_VALUE) {
      pipe_ = h;
      return true;
    }
    if (GetLastError() == ERROR_PIPE_BUSY) {
      if (!WaitNamedPipeW(name.c_str(), 80)) break;
    } else {
      if (attempt == 0) {
        (void)TryLaunchServer();
      }
      break;
    }
  }
  return false;
}

void IpcClient::Disconnect() {
  if (pipe_ != INVALID_HANDLE_VALUE) {
    CloseHandle(pipe_);
    pipe_ = INVALID_HANDLE_VALUE;
  }
  session_id_ = 0;
}

static bool WriteAllOverlapped(HANDLE h, HANDLE ev, const void* data, DWORD total, DWORD timeout_ms) {
  const BYTE* p = static_cast<const BYTE*>(data);
  DWORD written_total = 0;
  ULONGLONG start_ms = GetTickCount64();
  while (written_total < total) {
    ULONGLONG elapsed = GetTickCount64() - start_ms;
    if (elapsed >= timeout_ms) return false;
    DWORD remaining = static_cast<DWORD>(timeout_ms - elapsed);
    ResetEvent(ev);
    OVERLAPPED ov{};
    ov.hEvent = ev;
    DWORD chunk = 0;
    BOOL ok = WriteFile(h, p + written_total, total - written_total, &chunk, &ov);
    if (!ok) {
      DWORD err = GetLastError();
      if (err != ERROR_IO_PENDING) return false;
      DWORD w = WaitForSingleObject(ev, remaining);
      if (w != WAIT_OBJECT_0) {
        CancelIoEx(h, &ov);
        DWORD dummy = 0;
        GetOverlappedResult(h, &ov, &dummy, TRUE);
        return false;
      }
      if (!GetOverlappedResult(h, &ov, &chunk, FALSE)) return false;
    }
    if (chunk == 0) return false;
    written_total += chunk;
  }
  return true;
}

static bool ReadAllOverlapped(HANDLE h, HANDLE ev, void* data, DWORD total, DWORD timeout_ms) {
  BYTE* p = static_cast<BYTE*>(data);
  DWORD read_total = 0;
  ULONGLONG start_ms = GetTickCount64();
  while (read_total < total) {
    ULONGLONG elapsed = GetTickCount64() - start_ms;
    if (elapsed >= timeout_ms) return false;
    DWORD remaining = static_cast<DWORD>(timeout_ms - elapsed);
    ResetEvent(ev);
    OVERLAPPED ov{};
    ov.hEvent = ev;
    DWORD chunk = 0;
    BOOL ok = ReadFile(h, p + read_total, total - read_total, &chunk, &ov);
    if (!ok) {
      DWORD err = GetLastError();
      if (err != ERROR_IO_PENDING) return false;
      DWORD w = WaitForSingleObject(ev, remaining);
      if (w != WAIT_OBJECT_0) {
        CancelIoEx(h, &ov);
        DWORD dummy = 0;
        GetOverlappedResult(h, &ov, &dummy, TRUE);
        return false;
      }
      if (!GetOverlappedResult(h, &ov, &chunk, FALSE)) return false;
    }
    if (chunk == 0) return false;
    read_total += chunk;
  }
  return true;
}

bool IpcClient::SendAndRecvOnce(const std::string& req_json, std::string& resp_json,
                                bool* wrote_request) {
  if (wrote_request) *wrote_request = false;
  if (!EnsureConnected()) return false;
  if (req_json.size() > kMaxFrameBytes) return false;
  uint32_t req_len = static_cast<uint32_t>(req_json.size());
  if (!WriteAllOverlapped(pipe_, io_event_, &req_len, 4, kPipeIoTimeoutMs) ||
      !WriteAllOverlapped(pipe_, io_event_, req_json.data(), req_len, kPipeIoTimeoutMs)) {
    Disconnect();
    return false;
  }
  if (wrote_request) *wrote_request = true;
  uint32_t resp_len = 0;
  if (!ReadAllOverlapped(pipe_, io_event_, &resp_len, 4, kPipeIoTimeoutMs) ||
      resp_len == 0 || resp_len > kMaxFrameBytes) {
    Disconnect();
    return false;
  }
  resp_json.resize(resp_len);
  if (!ReadAllOverlapped(pipe_, io_event_, &resp_json[0], resp_len, kPipeIoTimeoutMs)) {
    Disconnect();
    return false;
  }
  return true;
}

bool IpcClient::ReconnectSession() {
  Disconnect();
  std::string req = "{\"cmd\":\"start_session\",\"app_name\":\"" + EscapeJson(app_name_) + "\"}";
  std::string resp;
  if (!SendAndRecvOnce(req, resp) || IsErrorResponse(resp)) return false;
  uint64_t sid = 0;
  if (!FindJsonUint64(resp, "session_id", sid) || sid == 0) return false;
  session_id_ = sid;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  if (has_focus_in_) {
    char buf[160];
    std::snprintf(buf, sizeof(buf),
                  "{\"cmd\":\"focus_in\",\"session_id\":%llu,\"inline_preedit\":%s}",
                  static_cast<unsigned long long>(session_id_),
                  inline_preedit_ ? "true" : "false");
    std::string fresp;
    if (SendAndRecvOnce(buf, fresp) && !IsErrorResponse(fresp)) {
      FindJsonBool(fresp, "isAsciiMode", is_ascii_mode_);
    }
  }
  return true;
}

template <typename BuildReq>
bool IpcClient::SendWithSessionRetry(BuildReq&& build_req, std::string& resp_json) {
  if (session_id_ == 0 && !StartSession(app_name_)) return false;
  bool wrote_request = false;
  if (SendAndRecvOnce(build_req(session_id_), resp_json, &wrote_request)) {
    if (!IsErrorResponse(resp_json)) return true;
    // 服务端重启或会话失效返回 error 时，仅当确实需要重建会话时重连；非幂等请求不因读超时重发
    return false;
  }
  if (wrote_request) {
    // 请求已写入服务端但等待回包超时：禁止重发非幂等按键/切换命令以免重复上屏或翻转两次
    return false;
  }
  if (!ReconnectSession()) return false;
  return SendAndRecvOnce(build_req(session_id_), resp_json);
}

bool IpcClient::StartSession(const std::string& app_name) {
  if (!app_name.empty()) {
    app_name_ = app_name;
  }
  std::string req = "{\"cmd\":\"start_session\",\"app_name\":\"" + EscapeJson(app_name_) + "\"}";
  std::string resp;
  bool had_pipe = (pipe_ != INVALID_HANDLE_VALUE);
  if (!SendAndRecvOnce(req, resp)) {
    if (!had_pipe || !SendAndRecvOnce(req, resp)) return false;
  }
  if (IsErrorResponse(resp)) return false;
  uint64_t sid = 0;
  if (!FindJsonUint64(resp, "session_id", sid) || sid == 0) return false;
  session_id_ = sid;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

void IpcClient::EndSession() {
  has_focus_in_ = false;
  if (session_id_ != 0 && pipe_ != INVALID_HANDLE_VALUE) {
    char buf[96];
    std::snprintf(buf, sizeof(buf), "{\"cmd\":\"end_session\",\"session_id\":%llu}",
                  static_cast<unsigned long long>(session_id_));
    std::string resp;
    SendAndRecvOnce(buf, resp);
  }
  Disconnect();
}

static IpcKeyReply ParseKeyReply(const std::string& resp, bool& ascii_out) {
  IpcKeyReply r;
  if (IsErrorResponse(resp)) {
    r.ok = false;
    return r;
  }
  r.ok = true;
  FindJsonBool(resp, "eaten", r.eaten);
  FindJsonBool(resp, "isComposing", r.is_composing);
  if (FindJsonBool(resp, "isAsciiMode", r.is_ascii_mode)) {
    ascii_out = r.is_ascii_mode;
  }
  FindJsonInt32(resp, "cursorDelta", r.cursor_delta);
  uint64_t del_before = 0;
  if (FindJsonUint64(resp, "deleteBefore", del_before)) {
    r.delete_before = static_cast<uint32_t>(del_before);
  }
  FindJsonBool(resp, "deleteNext", r.delete_next);
  std::string s;
  if (FindJsonString(resp, "commit", s)) {
    r.commit = Utf8ToWide(s);
  }
  if (FindJsonString(resp, "preedit", s)) {
    r.preedit = Utf8ToWide(s);
  }
  uint64_t caret = 0;
  if (FindJsonUint64(resp, "caretPos", caret)) {
    r.caret_pos = static_cast<size_t>(caret);
  }
  return r;
}

IpcKeyReply IpcClient::ProcessKey(int32_t keycode,
                                  int32_t mask,
                                  bool has_surrounding,
                                  const std::string& left_context,
                                  const std::string& right_context,
                                  bool no_learn) {
  std::string resp;
  auto build_req = [&](uint64_t sid) {
    char head[160];
    std::snprintf(head, sizeof(head),
                  "{\"cmd\":\"process_key\",\"session_id\":%llu,\"keycode\":%d,\"mask\":%d",
                  static_cast<unsigned long long>(sid), keycode, mask);
    std::string req(head);
    if (has_surrounding) {
      req += ",\"has_surrounding\":true,\"left_context\":\"";
      req += EscapeJson(left_context);
      req += "\",\"right_context\":\"";
      req += EscapeJson(right_context);
      req += "\"";
    }
    if (no_learn) {
      req += ",\"no_learn\":true";
    }
    req.push_back('}');
    return req;
  };
  if (!SendWithSessionRetry(build_req, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

IpcKeyReply IpcClient::CommitComposition() {
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return {};
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"commit_composition\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  if (!SendAndRecvOnce(buf, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

IpcKeyReply IpcClient::ClearComposition() {
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return {};
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"clear_composition\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  if (!SendAndRecvOnce(buf, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

bool IpcClient::FocusIn(bool inline_preedit) {
  has_focus_in_ = true;
  inline_preedit_ = inline_preedit;
  std::string resp;
  auto build_req = [&](uint64_t sid) {
    char buf[160];
    std::snprintf(buf, sizeof(buf),
                  "{\"cmd\":\"focus_in\",\"session_id\":%llu,\"inline_preedit\":%s}",
                  static_cast<unsigned long long>(sid),
                  inline_preedit ? "true" : "false");
    return std::string(buf);
  };
  if (!SendWithSessionRetry(build_req, resp) || IsErrorResponse(resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

void IpcClient::FocusOut() {
  has_focus_in_ = false;
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return;
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"focus_out\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  SendAndRecvOnce(buf, resp);
}

void IpcClient::UpdateCaret(const RECT& rc) {
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return;
  char buf[200];
  std::snprintf(
      buf, sizeof(buf),
      "{\"cmd\":\"update_caret\",\"session_id\":%llu,\"left\":%ld,\"top\":%ld,\"right\":%ld,\"bottom\":%ld}",
      static_cast<unsigned long long>(session_id_), rc.left, rc.top, rc.right, rc.bottom);
  std::string resp;
  SendAndRecvOnce(buf, resp);
}

bool IpcClient::SetOption(const std::string& option, bool value) {
  std::string resp;
  auto build_req = [&](uint64_t sid) {
    return std::string("{\"cmd\":\"set_option\",\"session_id\":") +
           std::to_string(sid) + ",\"option\":\"" + EscapeJson(option) +
           "\",\"value\":" + (value ? "true" : "false") + "}";
  };
  if (!SendWithSessionRetry(build_req, resp) || IsErrorResponse(resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

bool IpcClient::ToggleOption(const std::string& option) {
  std::string resp;
  auto build_req = [&](uint64_t sid) {
    return std::string("{\"cmd\":\"toggle_option\",\"session_id\":") +
           std::to_string(sid) + ",\"option\":\"" + EscapeJson(option) + "\"}";
  };
  if (!SendWithSessionRetry(build_req, resp) || IsErrorResponse(resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

bool IpcClient::ShowContextMenu(int32_t x, int32_t y) {
  std::string resp;
  auto build_req = [&](uint64_t sid) {
    char buf[160];
    std::snprintf(buf, sizeof(buf),
                  "{\"cmd\":\"show_context_menu\",\"session_id\":%llu,\"x\":%d,\"y\":%d}",
                  static_cast<unsigned long long>(sid), x, y);
    return std::string(buf);
  };
  return SendWithSessionRetry(build_req, resp) && !IsErrorResponse(resp);
}

}  // namespace echoime
