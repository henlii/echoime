#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 拉取官方 sherpa-onnx（静态链接 ONNX Runtime）Android AAR 至 app/libs/

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
SHERPA_VERSION="${SHERPA_ONNX_VERSION:-2.0.3}"
AAR_NAME="sherpa-onnx-static-link-onnxruntime-${SHERPA_VERSION}.aar"
OUTPUT_AAR="${1:-${REPO_ROOT}/app/libs/${AAR_NAME}}"
DOWNLOAD_URL="${SHERPA_ONNX_AAR_URL:-https://github.com/k2-fsa/sherpa-onnx/releases/download/v${SHERPA_VERSION}/${AAR_NAME}}"

mkdir -p "$(dirname "${OUTPUT_AAR}")"

if [[ -f "${OUTPUT_AAR}" ]] && python3 -c "import zipfile, sys; z=zipfile.ZipFile(sys.argv[1]); sys.exit(0 if z.testzip() is None else 1)" "${OUTPUT_AAR}" 2>/dev/null; then
    echo "已存在完整的 sherpa-onnx AAR：${OUTPUT_AAR}"
    exit 0
fi

TMP_AAR="${OUTPUT_AAR}.tmp"
cleanup() {
    rm -f "${TMP_AAR}"
}
trap cleanup EXIT

echo "正在下载 ${DOWNLOAD_URL} ..."
curl -fL --retry 3 --retry-delay 2 -o "${TMP_AAR}" "${DOWNLOAD_URL}"

python3 -c "import zipfile, sys; z=zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None" "${TMP_AAR}"
mv -f "${TMP_AAR}" "${OUTPUT_AAR}"

SIZE_HUMAN="$(du -h "${OUTPUT_AAR}" | cut -f1)"
echo "已就绪：${OUTPUT_AAR}（${SIZE_HUMAN}）"
