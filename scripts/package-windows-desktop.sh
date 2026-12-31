#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 一键交叉编译并装配 Windows x64 独立输入法绿色便携包与 Inno Setup 安装目录。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DESKTOP_DIR="$ROOT_DIR/desktop"
VERSION="$(python3 -c '
import re, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    txt = f.read()
m = re.search(r"(?m)^\s*version\s*=\s*\"([^\"]+)\"", txt)
print(m.group(1) if m else "0.4.0")
' "$DESKTOP_DIR/Cargo.toml")"
STAGE_DIR="$DESKTOP_DIR/dist/EchoIME-Windows-x64"
PORTABLE_ZIP="$DESKTOP_DIR/dist/EchoIME-Windows-x64-${VERSION}-portable.zip"

export PATH="$HOME/.cargo/bin:$PATH"

echo "[0/5] 构建微信极简风桌面前端 (desktop/webui) ..."
(
    cd "$DESKTOP_DIR/webui"
    if [ -f package-lock.json ]; then
        npm ci --no-audit --no-fund
    else
        npm install --no-audit --no-fund
    fi
    npm run build
)

echo "[1/5] 交叉编译 echoime-companion.exe (x86_64-pc-windows-gnu release) ..."
(cd "$DESKTOP_DIR" && cargo build --release --target x86_64-pc-windows-gnu)

echo "[2/5] 编译 64/32 位 Windows TSF 插件 DLL ..."
bash "$DESKTOP_DIR/tsf/build-tsf.sh"

echo "[3/5] 检查 WowType 词库数据与 WebView2Loader.dll 运行时 ..."
if [ ! -f "$DESKTOP_DIR/runtime/wowtype-data/lexicon.tsv" ]; then
    bash "$ROOT_DIR/scripts/fetch-wowtype-data.sh"
fi
if [ ! -f "$DESKTOP_DIR/runtime/WebView2Loader.dll" ]; then
    bash "$ROOT_DIR/scripts/fetch-windows-webview2-loader.sh"
fi

echo "[4/5] 装配发布目录：$STAGE_DIR ..."
mkdir -p "$STAGE_DIR"
rm -rf "$STAGE_DIR/rime.dll" "$STAGE_DIR/rime-ice.zip" "$STAGE_DIR/rime-data" "$STAGE_DIR/wowtype-data"
cp "$DESKTOP_DIR/target/x86_64-pc-windows-gnu/release/echoime-companion.exe" "$STAGE_DIR/"
cp "$DESKTOP_DIR/runtime/WebView2Loader.dll" "$STAGE_DIR/"
cp -r "$DESKTOP_DIR/runtime/wowtype-data" "$STAGE_DIR/wowtype-data"
find "$STAGE_DIR/wowtype-data" -name '*.wcache' -delete
if [ -f "$ROOT_DIR/scripts/daily-colloquial.tsv" ]; then
    mkdir -p "$STAGE_DIR/wowtype-data/seed-packs"
    cp "$ROOT_DIR/scripts/daily-colloquial.tsv" "$STAGE_DIR/wowtype-data/seed-packs/daily_chat.tsv"
fi
cp "$DESKTOP_DIR/tsf/build/echoime-tsf-x64.dll" "$STAGE_DIR/"
cp "$DESKTOP_DIR/tsf/build/echoime-tsf-x86.dll" "$STAGE_DIR/"
cp "$DESKTOP_DIR/assets/echoime.ico" "$STAGE_DIR/"
cp "$ROOT_DIR/NOTICE" "$STAGE_DIR/"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/"

TSF_SRC_SHA="$(python3 - "$DESKTOP_DIR" << 'PY'
import glob, hashlib, os, sys
desktop = sys.argv[1]
patterns = [
    os.path.join(desktop, "tsf", "*.cpp"),
    os.path.join(desktop, "tsf", "*.h"),
    os.path.join(desktop, "tsf", "*.def"),
    os.path.join(desktop, "tsf", "*.rc"),
]
files = []
for p in patterns:
    files.extend(glob.glob(p))
for ico in ("echoime.ico", "ime_zh.ico", "ime_en.ico"):
    cand = os.path.join(desktop, "assets", ico)
    if os.path.isfile(cand):
        files.append(cand)
h = hashlib.sha256()
for path in sorted(set(files)):
    rel = os.path.relpath(path, desktop).replace("\\", "/")
    h.update(rel.encode("utf-8") + b"\0")
    with open(path, "rb") as f:
        h.update(f.read())
    h.update(b"\0")
print(h.hexdigest())
PY
)"
printf '%s\n' "$TSF_SRC_SHA" > "$STAGE_DIR/tsf.sha256"
echo "TSF 源码哈希：$TSF_SRC_SHA"

cat > "$STAGE_DIR/register-ime.bat" << 'EOF'
@echo off
cd /d "%~dp0"
%SystemRoot%\System32\regsvr32.exe /s "%~dp0echoime-tsf-x64.dll"
%SystemRoot%\SysWOW64\regsvr32.exe /s "%~dp0echoime-tsf-x86.dll"
echo EchoIME Windows TSF IME registered.
pause
EOF

cat > "$STAGE_DIR/unregister-ime.bat" << 'EOF'
@echo off
cd /d "%~dp0"
taskkill /F /IM echoime-companion.exe >nul 2>&1
%SystemRoot%\System32\regsvr32.exe /u /s "%~dp0echoime-tsf-x64.dll"
%SystemRoot%\SysWOW64\regsvr32.exe /u /s "%~dp0echoime-tsf-x86.dll"
echo EchoIME Windows TSF IME unregistered.
pause
EOF

echo "[5/5] 打包绿色便携版 ZIP ..."
python3 - "$STAGE_DIR" "$PORTABLE_ZIP" << 'PY'
import os, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as zf:
    for root, _, files in os.walk(src):
        for name in sorted(files):
            full = os.path.join(root, name)
            rel = os.path.relpath(full, src)
            zf.write(full, os.path.join("EchoIME-Windows-x64", rel))
print(f"已生成便携包：{dst} ({os.path.getsize(dst) / (1024*1024):.1f} MiB)")
PY

if command -v iscc >/dev/null 2>&1; then
    echo "检测到 iscc，正在编译 Inno Setup 图形化安装程序 ..."
    iscc "/DMyAppVersion=${VERSION}" "/DTsfSrcSha=${TSF_SRC_SHA}" "$DESKTOP_DIR/installer/echoime-desktop.iss"
elif command -v docker >/dev/null 2>&1; then
    echo "检测到 docker，正在通过 amake/innosetup 编译图形化安装程序 ..."
    docker run --rm -v "$ROOT_DIR:/work" amake/innosetup:latest "/DMyAppVersion=${VERSION}" "/DTsfSrcSha=${TSF_SRC_SHA}" desktop/installer/echoime-desktop.iss
else
    echo "提示：本机未安装 iscc 或 docker；如需编译图形化安装包，请在 Windows 安装 Inno Setup 后执行："
    echo "  iscc desktop\\installer\\echoime-desktop.iss"
fi
