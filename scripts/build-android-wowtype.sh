#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
#
# 使用 Android NDK 交叉编译纯 Rust wowtype-core 静态库（libwowtype_core.a）。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT_DIR/desktop/third_party/wowtype-core/Cargo.toml"
OUT_ROOT="$ROOT_DIR/app/src/main/cpp/prebuilt/wowtype"

export PATH="$HOME/.cargo/bin:$PATH"

NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME:-/opt/android-sdk}/ndk/28.0.13004108}"
TOOLCHAIN="$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
if [[ ! -d "$TOOLCHAIN" ]]; then
    echo "未找到 Android NDK 工具链目录：$TOOLCHAIN" >&2
    exit 1
fi

if [[ "$#" -gt 0 ]]; then
    ABIS=("$@")
else
    ABIS=("arm64-v8a" "x86_64")
fi

for ABI in "${ABIS[@]}"; do
    case "$ABI" in
        arm64-v8a)
            TRIPLE="aarch64-linux-android"
            TRIPLE_ENV="AARCH64_LINUX_ANDROID"
            LINKER="$TOOLCHAIN/aarch64-linux-android23-clang"
            ;;
        x86_64)
            TRIPLE="x86_64-linux-android"
            TRIPLE_ENV="X86_64_LINUX_ANDROID"
            LINKER="$TOOLCHAIN/x86_64-linux-android23-clang"
            ;;
        armeabi-v7a)
            TRIPLE="armv7-linux-androideabi"
            TRIPLE_ENV="ARMV7_LINUX_ANDROIDEABI"
            LINKER="$TOOLCHAIN/armv7a-linux-androideabi23-clang"
            ;;
        x86)
            TRIPLE="i686-linux-android"
            TRIPLE_ENV="I686_LINUX_ANDROID"
            LINKER="$TOOLCHAIN/i686-linux-android23-clang"
            ;;
        *)
            echo "不支持的 ABI：$ABI" >&2
            exit 1
            ;;
    esac

    echo "正在编译 wowtype-core ($ABI / $TRIPLE) ..."
    env \
        "CARGO_TARGET_${TRIPLE_ENV}_LINKER=$LINKER" \
        "CC_${TRIPLE//-/_}=$LINKER" \
        "AR_${TRIPLE//-/_}=$TOOLCHAIN/llvm-ar" \
        cargo build --release --manifest-path "$MANIFEST" --target "$TRIPLE"

    SRC_LIB="$ROOT_DIR/desktop/target/$TRIPLE/release/libwowtype_core.a"
    if [[ ! -f "$SRC_LIB" ]]; then
        echo "未找到编译产物：$SRC_LIB" >&2
        exit 1
    fi
    mkdir -p "$OUT_ROOT/$ABI"
    cp "$SRC_LIB" "$OUT_ROOT/$ABI/libwowtype_core.a"
    ls -lh "$OUT_ROOT/$ABI/libwowtype_core.a"
done
