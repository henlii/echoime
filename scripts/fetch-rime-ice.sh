#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 拉取雾凇拼音（rime-ice）运行时文件并打包至 app/src/main/assets/echoime/rime-ice.zip

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
OUTPUT_ZIP="${1:-${REPO_ROOT}/app/src/main/assets/echoime/rime-ice.zip}"
RIME_ICE_REPO="${RIME_ICE_REPO:-https://github.com/iDvel/rime-ice.git}"
RIME_ICE_REF="${RIME_ICE_REF:-main}"

for cmd in git zip; do
    if ! command -v "${cmd}" >/dev/null 2>&1; then
        echo "错误：缺少必需命令 ${cmd}" >&2
        exit 1
    fi
done

TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

SRC_DIR="${TMP_DIR}/rime-ice"
STAGE_DIR="${TMP_DIR}/stage"
mkdir -p "${STAGE_DIR}" "$(dirname "${OUTPUT_ZIP}")"

echo "正在拉取雾凇拼音（${RIME_ICE_REPO} @ ${RIME_ICE_REF}）..."
git clone --depth=1 --branch "${RIME_ICE_REF}" "${RIME_ICE_REPO}" "${SRC_DIR}"

# 仅复制移动端运行时必需目录与方案文件，剔除 .git、桌面端配置与文档
REQUIRED_DIRS=(
    "cn_dicts"
    "en_dicts"
    "opencc"
    "lua"
)

for dir in "${REQUIRED_DIRS[@]}"; do
    if [[ -d "${SRC_DIR}/${dir}" ]]; then
        cp -a "${SRC_DIR}/${dir}" "${STAGE_DIR}/"
    else
        echo "警告：上游缺少目录 ${dir}" >&2
    fi
done

shopt -s nullglob
SINGLE_FILES=(
    "${SRC_DIR}/default.yaml"
    "${SRC_DIR}/rime_ice.schema.yaml"
    "${SRC_DIR}/rime_ice.dict.yaml"
    "${SRC_DIR}/t9.schema.yaml"
    "${SRC_DIR}"/double_pinyin*.schema.yaml
    "${SRC_DIR}/symbols_v.yaml"
    "${SRC_DIR}/symbols_caps_v.yaml"
    "${SRC_DIR}/radical_pinyin.schema.yaml"
    "${SRC_DIR}/radical_pinyin.dict.yaml"
    "${SRC_DIR}/melt_eng.schema.yaml"
    "${SRC_DIR}/melt_eng.dict.yaml"
    "${SRC_DIR}/custom_phrase.txt"
)
shopt -u nullglob

for file in "${SINGLE_FILES[@]}"; do
    if [[ -f "${file}" ]]; then
        cp -a "${file}" "${STAGE_DIR}/"
    fi
done

if [[ ! -f "${STAGE_DIR}/rime_ice.schema.yaml" ]]; then
    echo "错误：未找到 rime_ice.schema.yaml，终止打包。" >&2
    exit 1
fi

TMP_ZIP="${TMP_DIR}/rime-ice.zip"
(
    cd "${STAGE_DIR}"
    zip -q -r -9 "${TMP_ZIP}" .
)
mv -f "${TMP_ZIP}" "${OUTPUT_ZIP}"

SIZE_HUMAN="$(du -h "${OUTPUT_ZIP}" | cut -f1)"
echo "已生成雾凇拼音资源包：${OUTPUT_ZIP}（${SIZE_HUMAN}）"
