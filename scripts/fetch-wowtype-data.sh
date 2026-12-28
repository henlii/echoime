#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 按需下载并校验 WowType 语言模型数据包，并默认叠加构建白霜拼音（rime-frost）主词库（不纳入 Git 版本控制）。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT_DIR/desktop/runtime/wowtype-data"
S2T_SRC="$ROOT_DIR/desktop/third_party/wowtype-core/data/s2t.tsv"
OPENCC_LIC_SRC="$ROOT_DIR/desktop/third_party/wowtype-core/data/OPENCC-LICENSE"
DAILY_SEED_SRC="$ROOT_DIR/scripts/daily-colloquial.tsv"
FROST_BUILDER="$ROOT_DIR/scripts/build-frost-lexicon.py"

DATA_TAG="v0.7.18"
DATA_FILE="wowtype-data-rime-ice-2026.12.04.8.tar.gz"
DATA_URL="https://github.com/Gloridust/WowType/releases/download/${DATA_TAG}/${DATA_FILE}"
DATA_SHA256="9339e79d2192d85720e66c17ad24f10f46b7cdf9e743b3a28014f1eb5144a780"
LEXICON_STAMP="rime-frost-8b244a30"

FORCE=0
USE_RIME_ICE=0
FROST_SOURCE_DIR=""
while [[ "$#" -gt 0 ]]; do
    case "$1" in
        --force) FORCE=1 ;;
        --rime-ice) USE_RIME_ICE=1 ;;
        --frost-source-dir)
            shift
            FROST_SOURCE_DIR="${1:-}"
            ;;
        *)
            echo "未知参数：$1" >&2
            exit 1
            ;;
    esac
    shift
done

EXPECTED_STAMP="${DATA_SHA256}:${LEXICON_STAMP}"
if [[ "$USE_RIME_ICE" -eq 1 ]]; then
    EXPECTED_STAMP="${DATA_SHA256}:rime-ice"
fi

ANDROID_ZIP="$ROOT_DIR/app/src/main/assets/echoime/wowtype-data.zip"

sync_seed_packs() {
    local dst_dir="$1"
    if [[ -f "$DAILY_SEED_SRC" ]]; then
        mkdir -p "$dst_dir/seed-packs"
        cp "$DAILY_SEED_SRC" "$dst_dir/seed-packs/daily_chat.tsv"
    fi
}

pack_android_zip() {
    mkdir -p "$(dirname "$ANDROID_ZIP")"
    python3 - "$OUT_DIR" "$ANDROID_ZIP" << 'PY'
import os, sys, zipfile

src_dir, dst_zip = sys.argv[1], sys.argv[2]
include_files = [
    "lexicon.tsv",
    "english.txt",
    "words.lm",
    "nnlm.bin",
    "s2t.tsv",
    "LICENSE",
    "OPENCC-LICENSE",
    "SOURCE.txt",
    "VERSION",
    "seed-packs/daily_chat.tsv",
]
tmp_zip = dst_zip + ".tmp"
with zipfile.ZipFile(tmp_zip, "w", zipfile.ZIP_DEFLATED) as zf:
    for name in include_files:
        p = os.path.join(src_dir, name)
        if os.path.isfile(p):
            zf.write(p, name)
os.replace(tmp_zip, dst_zip)
print(f"已生成 Android 词库包：{dst_zip} ({os.path.getsize(dst_zip) / (1024*1024):.1f} MiB)")
PY
}

if [[ "$FORCE" -eq 0 && -f "$OUT_DIR/lexicon.tsv" && -f "$OUT_DIR/s2t.tsv" && -f "$OUT_DIR/.source.sha256" ]]; then
    cur_sha="$(tr -d '[:space:]' < "$OUT_DIR/.source.sha256" || true)"
    if [[ "$cur_sha" == "$EXPECTED_STAMP" ]]; then
        sync_seed_packs "$OUT_DIR"
        echo "WowType 数据目录已就绪（指纹匹配）：$OUT_DIR"
        if [[ ! -f "$ANDROID_ZIP" || ( -f "$DAILY_SEED_SRC" && "$DAILY_SEED_SRC" -nt "$ANDROID_ZIP" ) || "$OUT_DIR/lexicon.tsv" -nt "$ANDROID_ZIP" ]]; then
            pack_android_zip
        fi
        exit 0
    fi
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

ARCHIVE="$TMP_DIR/$DATA_FILE"
echo "正在下载 ${DATA_FILE} ..."
curl -fsSL --retry 3 -o "$ARCHIVE" "$DATA_URL"

ACTUAL_SHA="$(python3 -c '
import hashlib, sys
h = hashlib.sha256()
with open(sys.argv[1], "rb") as f:
    for chunk in iter(lambda: f.read(1 << 20), b""):
        h.update(chunk)
print(h.hexdigest())
' "$ARCHIVE")"

if [[ "$ACTUAL_SHA" != "$DATA_SHA256" ]]; then
    echo "SHA256 校验失败：期望 ${DATA_SHA256}，实际 ${ACTUAL_SHA}" >&2
    exit 1
fi

STAGE="$TMP_DIR/extracted"
mkdir -p "$STAGE"

python3 - "$ARCHIVE" "$STAGE" << 'PY'
import os, shutil, sys, tarfile

archive_path, dst_dir = sys.argv[1], sys.argv[2]
with tarfile.open(archive_path, "r:gz") as tf:
    members = tf.getmembers()
    safe_files = []
    for m in members:
        name = m.name.lstrip("./")
        if not name or m.isdir():
            continue
        if name.startswith("/") or ".." in name.split("/"):
            raise SystemExit(f"拒绝非法压缩路径：{m.name}")
        if not m.isfile():
            continue
        safe_files.append((m, name))

    # 若所有文件都在同一个顶层子目录下，则剥离该顶层目录
    top_dirs = {name.split("/")[0] for _, name in safe_files if "/" in name}
    has_root_file = any("/" not in name for _, name in safe_files)
    strip_prefix = (next(iter(top_dirs)) + "/") if (len(top_dirs) == 1 and not has_root_file) else ""

    for m, name in safe_files:
        rel = name[len(strip_prefix):] if strip_prefix and name.startswith(strip_prefix) else name
        out_path = os.path.join(dst_dir, rel)
        os.makedirs(os.path.dirname(out_path), exist_ok=True)
        with tf.extractfile(m) as src, open(out_path, "wb") as dst:
            shutil.copyfileobj(src, dst)
PY

if [[ ! -f "$STAGE/lexicon.tsv" ]]; then
    echo "数据包缺少 lexicon.tsv：$ARCHIVE" >&2
    exit 1
fi

if [[ "$USE_RIME_ICE" -eq 0 && -f "$FROST_BUILDER" ]]; then
    if [[ -n "$FROST_SOURCE_DIR" ]]; then
        python3 "$FROST_BUILDER" --source-dir "$FROST_SOURCE_DIR" --output "$STAGE/lexicon.tsv" --self-test
    else
        python3 "$FROST_BUILDER" --output "$STAGE/lexicon.tsv" --self-test
    fi
fi
if [[ -f "$S2T_SRC" ]]; then
    cp "$S2T_SRC" "$STAGE/s2t.tsv"
fi
if [[ -f "$OPENCC_LIC_SRC" ]]; then
    cp "$OPENCC_LIC_SRC" "$STAGE/OPENCC-LICENSE"
fi
sync_seed_packs "$STAGE"
printf '%s\n' "$EXPECTED_STAMP" > "$STAGE/.source.sha256"

mkdir -p "$(dirname "$OUT_DIR")"
rm -rf "$OUT_DIR"
mv "$STAGE" "$OUT_DIR"

echo "已就绪：$OUT_DIR"
ls -lh "$OUT_DIR"
pack_android_zip
