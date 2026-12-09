#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 从官方 NuGet 下载 Microsoft.Web.WebView2 并提取 x64 WebView2Loader.dll 与 WebView2.h。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
RUNTIME_DIR="$ROOT_DIR/desktop/runtime"
VERSION="${WEBVIEW2_NUGET_VERSION:-1.0.2903.40}"
NUGET_URL="https://www.nuget.org/api/v2/package/Microsoft.Web.WebView2/${VERSION}"

mkdir -p "$RUNTIME_DIR"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

NUPKG="$TMP_DIR/webview2.nupkg"
echo "正在下载官方 Microsoft.Web.WebView2 ${VERSION} ..."
curl -fL --retry 3 --connect-timeout 20 -o "$NUPKG" "$NUGET_URL"

python3 - "$NUPKG" "$RUNTIME_DIR" << 'PY'
import os, sys, zipfile
nupkg, out_dir = sys.argv[1], sys.argv[2]
targets = {
    "runtimes/win-x64/native/WebView2Loader.dll": os.path.join(out_dir, "WebView2Loader.dll"),
    "build/native/include/WebView2.h": os.path.join(out_dir, "WebView2.h"),
}
with zipfile.ZipFile(nupkg, "r") as zf:
    names = set(zf.namelist())
    for src, dst in targets.items():
        if src not in names:
            raise SystemExit(f"未在 NuGet 包中找到 {src}")
        with zf.open(src) as fin, open(dst, "wb") as fout:
            fout.write(fin.read())
        print(f"已提取：{dst} ({os.path.getsize(dst)} bytes)")
PY
