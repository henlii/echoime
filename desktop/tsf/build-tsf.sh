#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
# 在 Linux 上直接交叉编译 64 位与 32 位独立 EchoIME Windows TSF DLL。
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
OUT="${DIR}/build"
mkdir -p "${OUT}"

SRCS=(
  "${DIR}/dllmain.cpp"
  "${DIR}/key_event.cpp"
  "${DIR}/ipc_client.cpp"
  "${DIR}/tsf_service.cpp"
  "${DIR}/display_attribute.cpp"
  "${DIR}/lang_bar.cpp"
  "${DIR}/register.cpp"
)

COMMON_FLAGS=(
  -std=c++17
  -O2
  -Wall
  -Wextra
  -Wno-unused-parameter
  -DUNICODE
  -D_UNICODE
  -DWIN32_LEAN_AND_MEAN
  -shared
  -static
  -static-libgcc
  -static-libstdc++
  -Wl,--enable-stdcall-fixup
  -Wl,--no-insert-timestamp
  "-ffile-prefix-map=${DIR}=."
  -s
)

LIBS=(-lole32 -loleaut32 -luuid -ladvapi32 -luser32 -lgdi32)

echo "[echoime-tsf] 编译 64 位 echoime-tsf-x64.dll ..."
x86_64-w64-mingw32-windres "${DIR}/echoime_tsf.rc" -O coff -o "${OUT}/res_x64.o"
x86_64-w64-mingw32-g++ "${COMMON_FLAGS[@]}" \
  "${SRCS[@]}" "${OUT}/res_x64.o" "${DIR}/echoime_tsf.def" \
  "${LIBS[@]}" -o "${OUT}/echoime-tsf-x64.dll"

echo "[echoime-tsf] 编译 32 位 echoime-tsf-x86.dll ..."
i686-w64-mingw32-windres "${DIR}/echoime_tsf.rc" -O coff -o "${OUT}/res_x86.o"
i686-w64-mingw32-g++ "${COMMON_FLAGS[@]}" \
  "${SRCS[@]}" "${OUT}/res_x86.o" "${DIR}/echoime_tsf.def" \
  "${LIBS[@]}" -o "${OUT}/echoime-tsf-x86.dll"

ls -lh "${OUT}/echoime-tsf-x64.dll" "${OUT}/echoime-tsf-x86.dll"
echo "[echoime-tsf] x64 依赖："
x86_64-w64-mingw32-objdump -p "${OUT}/echoime-tsf-x64.dll" | grep "DLL Name"
echo "[echoime-tsf] x86 依赖："
i686-w64-mingw32-objdump -p "${OUT}/echoime-tsf-x86.dll" | grep "DLL Name"
