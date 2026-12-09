#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
# 拉取官方 librime Windows x64 运行时（rime.dll + opencc）到 desktop/runtime/（不纳入 Git 跟踪）。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
RUNTIME_DIR="${ROOT_DIR}/desktop/runtime"
VERSION="${LIBRIME_VERSION:-1.18.0}"
ARCHIVE_NAME="rime-${VERSION}-Windows-msvc-x64.7z"
URL="https://github.com/rime/librime/releases/download/${VERSION}/${ARCHIVE_NAME}"

mkdir -p "${RUNTIME_DIR}/opencc"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "[echoime] 下载 ${URL} ..."
curl -fL --retry 3 --connect-timeout 15 -o "${TMP_DIR}/${ARCHIVE_NAME}" "${URL}"

echo "[echoime] 解压 ${ARCHIVE_NAME} ..."
7z x -y -o"${TMP_DIR}/extracted" "${TMP_DIR}/${ARCHIVE_NAME}" >/dev/null

RIME_DLL="$(find "${TMP_DIR}/extracted" -type f -name 'rime.dll' | head -n 1)"
if [[ -z "${RIME_DLL}" ]]; then
    echo "错误：压缩包中未找到 rime.dll" >&2
    exit 1
fi
cp -f "${RIME_DLL}" "${RUNTIME_DIR}/rime.dll"

OPENCC_DIR="$(find "${TMP_DIR}/extracted" -type d -name 'opencc' | head -n 1)"
if [[ -n "${OPENCC_DIR}" ]]; then
    cp -rf "${OPENCC_DIR}/." "${RUNTIME_DIR}/opencc/"
fi

echo "[echoime] 已就绪：${RUNTIME_DIR}/rime.dll"
ls -lh "${RUNTIME_DIR}/rime.dll"
if command -v x86_64-w64-mingw32-objdump >/dev/null 2>&1; then
    echo "[echoime] rime.dll 依赖检查："
    x86_64-w64-mingw32-objdump -p "${RUNTIME_DIR}/rime.dll" | grep "DLL Name" || true
fi
