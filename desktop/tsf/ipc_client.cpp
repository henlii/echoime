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

static bool FindJsonString(const std::string& json, const char* key, std::string& out) {
  std::string pat = std::string("\"") + key + "\":\"";
  size_t pos = json.find(pat);
  if (pos == std::string::npos) return false;
  pos += pat.size();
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
        case 'n': out.push_back('\n'); break;
        case 'r': out.push_back('\r'); break;
        case 't': out.push_back('\t'); break;
        case 'u': {
          if (pos + 4 <= json.size()) {
            unsigned int cp = 0;
            std::sscanf(json.c_str() + pos, "%4x", &cp);
            pos += 4;
            if (cp < 0x80) {
              out.push_back(static_cast<char>(cp));
            } else if (cp < 0x800) {
              out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
              out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
            } else {
              out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
              out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
              out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
            }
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

IpcClient::IpcClient() = default;

IpcClient::~IpcClient() {
  Disconnect();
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
    Sleep(200);
    return true;
  }
  return false;
}

bool IpcClient::EnsureConnected() {
  if (pipe_ != INVALID_HANDLE_VALUE) return true;
  std::wstring name = PipeName();
  for (int attempt = 0; attempt < 2; ++attempt) {
    HANDLE h = CreateFileW(name.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr,
                           OPEN_EXISTING, 0, nullptr);
    if (h != INVALID_HANDLE_VALUE) {
      pipe_ = h;
      return true;
    }
    if (GetLastError() == ERROR_PIPE_BUSY) {
      WaitNamedPipeW(name.c_str(), 150);
    } else if (attempt == 0) {
      if (!TryLaunchServer()) break;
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

static bool WriteAll(HANDLE h, const void* data, DWORD total) {
  const BYTE* p = static_cast<const BYTE*>(data);
  DWORD written_total = 0;
  while (written_total < total) {
    DWORD chunk = 0;
    if (!WriteFile(h, p + written_total, total - written_total, &chunk, nullptr) || chunk == 0) {
      return false;
    }
    written_total += chunk;
  }
  return true;
}

static bool ReadAll(HANDLE h, void* data, DWORD total) {
  BYTE* p = static_cast<BYTE*>(data);
  DWORD read_total = 0;
  while (read_total < total) {
    DWORD chunk = 0;
    if (!ReadFile(h, p + read_total, total - read_total, &chunk, nullptr) || chunk == 0) {
      return false;
    }
    read_total += chunk;
  }
  return true;
}

bool IpcClient::SendAndRecv(const std::string& req_json, std::string& resp_json) {
  if (!EnsureConnected()) return false;
  if (req_json.size() > kMaxFrameBytes) return false;
  uint32_t req_len = static_cast<uint32_t>(req_json.size());
  if (!WriteAll(pipe_, &req_len, 4) || !WriteAll(pipe_, req_json.data(), req_len)) {
    Disconnect();
    return false;
  }
  uint32_t resp_len = 0;
  if (!ReadAll(pipe_, &resp_len, 4) || resp_len == 0 || resp_len > kMaxFrameBytes) {
    Disconnect();
    return false;
  }
  resp_json.resize(resp_len);
  if (!ReadAll(pipe_, &resp_json[0], resp_len)) {
    Disconnect();
    return false;
  }
  return true;
}

bool IpcClient::StartSession(const std::string& app_name) {
  std::string req = "{\"cmd\":\"start_session\",\"app_name\":\"" + EscapeJson(app_name) + "\"}";
  std::string resp;
  if (!SendAndRecv(req, resp)) return false;
  uint64_t sid = 0;
  if (!FindJsonUint64(resp, "session_id", sid) || sid == 0) return false;
  session_id_ = sid;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

void IpcClient::EndSession() {
  if (session_id_ != 0 && pipe_ != INVALID_HANDLE_VALUE) {
    char buf[96];
    std::snprintf(buf, sizeof(buf), "{\"cmd\":\"end_session\",\"session_id\":%llu}",
                  static_cast<unsigned long long>(session_id_));
    std::string resp;
    SendAndRecv(buf, resp);
  }
  Disconnect();
}

static IpcKeyReply ParseKeyReply(const std::string& resp, bool& ascii_out) {
  IpcKeyReply r;
  r.ok = true;
  FindJsonBool(resp, "eaten", r.eaten);
  FindJsonBool(resp, "isComposing", r.is_composing);
  if (FindJsonBool(resp, "isAsciiMode", r.is_ascii_mode)) {
    ascii_out = r.is_ascii_mode;
  }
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
  if (session_id_ == 0 && !StartSession("")) return {};
  char head[160];
  std::snprintf(head, sizeof(head),
                "{\"cmd\":\"process_key\",\"session_id\":%llu,\"keycode\":%d,\"mask\":%d",
                static_cast<unsigned long long>(session_id_), keycode, mask);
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
  std::string resp;
  if (!SendAndRecv(req, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

IpcKeyReply IpcClient::CommitComposition() {
  if (session_id_ == 0) return {};
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"commit_composition\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  if (!SendAndRecv(buf, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

IpcKeyReply IpcClient::ClearComposition() {
  if (session_id_ == 0) return {};
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"clear_composition\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  if (!SendAndRecv(buf, resp)) return {};
  return ParseKeyReply(resp, is_ascii_mode_);
}

bool IpcClient::FocusIn(bool inline_preedit) {
  if (session_id_ == 0 && !StartSession("")) return false;
  char buf[160];
  std::snprintf(buf, sizeof(buf),
                "{\"cmd\":\"focus_in\",\"session_id\":%llu,\"inline_preedit\":%s}",
                static_cast<unsigned long long>(session_id_),
                inline_preedit ? "true" : "false");
  std::string resp;
  if (!SendAndRecv(buf, resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

void IpcClient::FocusOut() {
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return;
  char buf[128];
  std::snprintf(buf, sizeof(buf), "{\"cmd\":\"focus_out\",\"session_id\":%llu}",
                static_cast<unsigned long long>(session_id_));
  std::string resp;
  SendAndRecv(buf, resp);
}

void IpcClient::UpdateCaret(const RECT& rc) {
  if (session_id_ == 0 || pipe_ == INVALID_HANDLE_VALUE) return;
  char buf[200];
  std::snprintf(
      buf, sizeof(buf),
      "{\"cmd\":\"update_caret\",\"session_id\":%llu,\"left\":%ld,\"top\":%ld,\"right\":%ld,\"bottom\":%ld}",
      static_cast<unsigned long long>(session_id_), rc.left, rc.top, rc.right, rc.bottom);
  std::string resp;
  SendAndRecv(buf, resp);
}

bool IpcClient::SetOption(const std::string& option, bool value) {
  if (session_id_ == 0 && !StartSession("")) return false;
  std::string req = "{\"cmd\":\"set_option\",\"session_id\":" +
                    std::to_string(session_id_) + ",\"option\":\"" + EscapeJson(option) +
                    "\",\"value\":" + (value ? "true" : "false") + "}";
  std::string resp;
  if (!SendAndRecv(req, resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

bool IpcClient::ToggleOption(const std::string& option) {
  if (session_id_ == 0 && !StartSession("")) return false;
  std::string req = "{\"cmd\":\"toggle_option\",\"session_id\":" +
                    std::to_string(session_id_) + ",\"option\":\"" + EscapeJson(option) + "\"}";
  std::string resp;
  if (!SendAndRecv(req, resp)) return false;
  FindJsonBool(resp, "isAsciiMode", is_ascii_mode_);
  return true;
}

bool IpcClient::ShowContextMenu(int32_t x, int32_t y) {
  if (session_id_ == 0 && !StartSession("")) return false;
  char buf[160];
  std::snprintf(buf, sizeof(buf),
                "{\"cmd\":\"show_context_menu\",\"session_id\":%llu,\"x\":%d,\"y\":%d}",
                static_cast<unsigned long long>(session_id_), x, y);
  std::string resp;
  return SendAndRecv(buf, resp);
}

}  // namespace echoime
