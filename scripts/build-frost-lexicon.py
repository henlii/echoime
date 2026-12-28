#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
"""
拉取并构建基于白霜拼音（gaboolic/rime-frost，GPL-3.0）的 EchoIME WowType 词库 `lexicon.tsv`。

特点：
- 固定上游 commit SHA 保证构建可复现，亦支持 `--source-dir` 复用本地已下载的 `cn_dicts/` 文件；
- 统一词频总尺度至 `7.7e9`（与 wowtype-core 的 `EXACT_PROTECT_MIN_FREQ = 1000` 等阈值保持一致）；
- 保留 `41448.dict.yaml` 中生僻单字的 `< 1.0` 频次（0.5）以兼容引擎生僻字后置规则；
- 仅对分词统计导致低估的「一（yi）」做单字保底校准（确保「一」排在「以」之前），其余保持白霜原始相对分布。
"""

import argparse
import os
import re
import sys
import tempfile
import unicodedata
import urllib.request
from pathlib import Path
from typing import Dict, List, Set, Tuple

FROST_REPO = "gaboolic/rime-frost"
FROST_COMMIT = "8b244a30e747e7aa1ce3d720ff5351c82cf61ea9"
FROST_VERSION = "2026.12.28.0"
TARGET_TOTAL_FREQ = 7_700_000_000.0

DICT_SPECS: List[Tuple[str, bool]] = [
    ("8105.dict.yaml", False),
    ("41448.dict.yaml", True),
    ("base.dict.yaml", False),
    ("ext.dict.yaml", False),
    ("tencent.dict.yaml", False),
    ("others.dict.yaml", False),
]

SYL_RE = re.compile(r"^[a-z]+$")


def strip_tones(s: str) -> str:
    s = s.replace("ǖ", "ü").replace("ǘ", "ü").replace("ǚ", "ü").replace("ǜ", "ü")
    out: List[str] = []
    for ch in s:
        if ch == "ü":
            out.append("ü")
        else:
            for c in unicodedata.normalize("NFD", ch):
                if unicodedata.category(c) != "Mn":
                    out.append(c)
    return "".join(out)


def norm_syl(s: str) -> str:
    s = strip_tones(s.strip().lower())
    if ";" in s:
        s = s.split(";", 1)[0]
    if "ü" in s:
        if s.startswith(("n", "l")):
            s = s.replace("ü", "v")
        else:
            s = s.replace("ü", "u")
    if s in ("nue", "lue"):
        s = s[0] + "ve"
    elif s in ("nu:", "lu:"):
        s = s[0] + "v"
    return s


def norm_pinyin(py: str) -> str | None:
    toks = [norm_syl(t) for t in py.strip().split() if t.strip()]
    if not toks:
        return None
    for t in toks:
        if not SYL_RE.match(t):
            return None
    return " ".join(toks)


def download_frost_dicts(dst_dir: Path, commit: str) -> None:
    dst_dir.mkdir(parents=True, exist_ok=True)
    for name, _ in DICT_SPECS:
        url = f"https://raw.githubusercontent.com/{FROST_REPO}/{commit}/cn_dicts/{name}"
        target = dst_dir / name
        print(f"正在下载 {name} ({commit[:8]}) ...", file=sys.stderr)
        req = urllib.request.Request(url, headers={"User-Agent": "EchoIME-DictBuilder/1.0"})
        with urllib.request.urlopen(req, timeout=60) as resp:
            data = resp.read()
        target.write_bytes(data)


def build_lexicon(src_dir: Path, out_path: Path, commit: str) -> Dict[str, int]:
    merged: Dict[Tuple[str, str], float] = {}
    rare_keys: Set[Tuple[str, str]] = set()

    for name, is_rare in DICT_SPECS:
        path = src_dir / name
        if not path.is_file():
            raise FileNotFoundError(f"缺少白霜词库文件：{path}")
        in_body = False
        with path.open(encoding="utf-8", errors="ignore") as f:
            for raw in f:
                s = raw.strip()
                if not in_body:
                    if s == "...":
                        in_body = True
                    continue
                if not s or s.startswith("#"):
                    continue
                parts = raw.rstrip("\r\n").split("\t")
                if len(parts) < 2:
                    continue
                word = parts[0].strip()
                py = norm_pinyin(parts[1])
                if not word or not py:
                    continue
                if len(parts) >= 3 and parts[2].strip():
                    try:
                        fr = float(parts[2].strip())
                    except ValueError:
                        fr = 0.0
                else:
                    fr = 0.0
                key = (py, word)
                if is_rare and len(word) == 1 and fr <= 1.0:
                    if key not in merged:
                        merged[key] = 0.0
                        rare_keys.add(key)
                    continue
                if key in rare_keys and fr > 0.0:
                    rare_keys.discard(key)
                merged[key] = merged.get(key, 0.0) + max(fr, 0.0)

    # 校准分词统计中被高频词组吸收而偏低的极少数常用单字（如「一个/一起」吸收「一」、「测试/检测」吸收「测」）
    char_floors = [
        (("yi", "一"), ("yi", "以"), 2.0),
        (("ce", "测"), ("ce", "侧"), 1.25),
    ]
    for target_key, ref_key, ratio in char_floors:
        ref_val = merged.get(ref_key, 0.0)
        if ref_val > 0.0 and merged.get(target_key, 0.0) < ref_val * ratio:
            merged[target_key] = ref_val * ratio

    pos_total = sum(fr for k, fr in merged.items() if k not in rare_keys and fr > 0.0)
    if pos_total <= 0.0:
        raise RuntimeError("白霜词库有效频次总和为 0")
    scale = TARGET_TOTAL_FREQ / pos_total

    entries: List[Tuple[float, str, str]] = []
    single_cnt = 0
    rare_cnt = 0
    for (py, w), fr in merged.items():
        if len(w) == 1:
            single_cnt += 1
        if (py, w) in rare_keys or (len(w) == 1 and fr <= 1.0):
            out_fr = 0.5
            rare_cnt += 1
        elif fr <= 0.0:
            out_fr = 1.0
        else:
            out_fr = max(1.0, float(round(fr * scale)))
        entries.append((out_fr, py, w))

    entries.sort(key=lambda x: (-x[0], x[1], x[2]))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = out_path.with_suffix(out_path.suffix + ".tmp")
    with tmp_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# 由 scripts/build-frost-lexicon.py 生成，来源：gaboolic/rime-frost (GPL-3.0)\n")
        f.write(f"# wowtype-data: lexicon.tsv {FROST_VERSION} rime-frost {commit[:8]}\n")
        f.write("# 拼音<TAB>词<TAB>频次\n")
        for fr, py, w in entries:
            if fr < 1.0:
                f.write(f"{py}\t{w}\t{fr:.1f}\n")
            else:
                f.write(f"{py}\t{w}\t{int(fr)}\n")
    os.replace(tmp_path, out_path)
    return {
        "entries": len(entries),
        "single_chars": single_cnt,
        "rare_chars": rare_cnt,
    }


def self_test(tsv_path: Path) -> None:
    total = 0
    yi_chars: List[Tuple[float, str]] = []
    with tsv_path.open(encoding="utf-8") as f:
        for idx, line in enumerate(f, 1):
            if not line or line.startswith("#"):
                continue
            parts = line.rstrip("\n").split("\t")
            assert len(parts) == 3, f"第 {idx} 行列数非法：{line!r}"
            py, word, fr_s = parts
            fr = float(fr_s)
            assert fr > 0.0, f"第 {idx} 行频次非正：{line!r}"
            total += 1
            if py == "yi" and len(word) == 1:
                yi_chars.append((fr, word))
    assert total >= 800_000, f"词条数异常偏低：{total}"
    yi_chars.sort(key=lambda x: -x[0])
    assert yi_chars and yi_chars[0][1] == "一", f"单字 yi 首位应为「一」，实际：{yi_chars[:5]}"
    print(f"self-test PASSED: entries={total}, yi_top5={[w for _, w in yi_chars[:5]]}")


def main() -> None:
    parser = argparse.ArgumentParser(description="构建白霜拼音（rime-frost）WowType lexicon.tsv")
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("desktop/runtime/wowtype-data/lexicon.tsv"),
        help="输出 lexicon.tsv 路径",
    )
    parser.add_argument(
        "--source-dir",
        type=Path,
        default=None,
        help="本地已下载的 cn_dicts 目录（不传则自动从 GitHub 拉取固定 commit）",
    )
    parser.add_argument("--commit", default=FROST_COMMIT, help="上游 rime-frost commit SHA")
    parser.add_argument("--self-test", action="store_true", help="构建后执行格式与单字自检")
    args = parser.parse_args()

    if args.source_dir is not None:
        stats = build_lexicon(args.source_dir, args.output, args.commit)
    else:
        with tempfile.TemporaryDirectory(prefix="echoime_frost_") as td:
            src_dir = Path(td)
            download_frost_dicts(src_dir, args.commit)
            stats = build_lexicon(src_dir, args.output, args.commit)

    print(
        f"已生成白霜词库：{args.output} "
        f"(entries={stats['entries']}, single_chars={stats['single_chars']}, rare={stats['rare_chars']})"
    )
    if args.self_test:
        self_test(args.output)


if __name__ == "__main__":
    main()
