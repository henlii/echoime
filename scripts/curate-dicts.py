#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
"""
EchoIME 分类词库定期整理脚本：
- 从开源上游（WowType hotwords、rime-ice、THUOCL 等）拉取并清洗分类词库
- 使用基础词库精确多音字表 + pypinyin 兜底生成标准空格分隔拼音 TSV
- 内置防频繁变动策略：
  1. 已发布分类永不自动删除或改名；
  2. 新热门候选分类按冷却期（默认 30 天）最多自动晋升 1 个，避免列表频繁抖动；
  3. 单个分类包变更词条数低于阈值且未超期时复用旧版本，减少客户端无效下载。
"""

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Dict, List, Optional, Tuple

try:
    from pypinyin import Style, lazy_pinyin
except ImportError:
    Style = None
    lazy_pinyin = None

CJK_RE = re.compile(r"^[\u4e00-\u9fff]{2,12}$")
PINYIN_SYL_RE = re.compile(r"^[a-z]{1,6}$")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def parse_iso_utc(value: str) -> Optional[dt.datetime]:
    if not value:
        return None
    try:
        s = value.strip().replace("Z", "+00:00")
        parsed = dt.datetime.fromisoformat(s)
        if parsed.tzinfo is None:
            parsed = parsed.replace(tzinfo=dt.timezone.utc)
        return parsed.astimezone(dt.timezone.utc)
    except ValueError:
        return None


def days_between(older_iso: str, now_utc: dt.datetime) -> float:
    old = parse_iso_utc(older_iso)
    if old is None:
        return 9999.0
    return (now_utc - old).total_seconds() / 86400.0


def normalize_pinyin(raw: str, word_len: int) -> Optional[str]:
    cleaned = raw.strip().lower().replace("'", " ").replace("ü", "v").replace("u:", "v")
    parts = [p for p in cleaned.split() if p]
    if len(parts) != word_len:
        return None
    for p in parts:
        if not PINYIN_SYL_RE.match(p):
            return None
    return " ".join(parts)


def load_base_pronunciation_map(base_lexicon: Optional[Path]) -> Dict[str, str]:
    """从基础词库加载 词 -> 最高频拼音 映射，用于 THUOCL 等无拼音词表的多音字精准注音。"""
    if not base_lexicon or not base_lexicon.is_file():
        return {}
    best: Dict[str, Tuple[float, str]] = {}
    with base_lexicon.open("r", encoding="utf-8", errors="ignore") as f:
        for line in f:
            if not line or line.startswith("#"):
                continue
            cols = line.rstrip("\r\n").split("\t")
            if len(cols) < 2:
                continue
            py, word = cols[0].strip(), cols[1].strip()
            if not CJK_RE.match(word):
                continue
            freq = 0.0
            if len(cols) >= 3:
                try:
                    freq = float(cols[2])
                except ValueError:
                    freq = 0.0
            norm = normalize_pinyin(py, len(word))
            if not norm:
                continue
            prev = best.get(word)
            if prev is None or freq > prev[0]:
                best[word] = (freq, norm)
    return {w: py for w, (_, py) in best.items()}


def word_to_pinyin(word: str, base_map: Dict[str, str]) -> Optional[str]:
    if word in base_map:
        return base_map[word]
    if lazy_pinyin is None or Style is None:
        return None
    syls = lazy_pinyin(word, style=Style.NORMAL, v_to_u=False, errors="ignore")
    if len(syls) != len(word):
        return None
    norm = normalize_pinyin(" ".join(syls), len(word))
    return norm


def fetch_text(url: str, timeout: int = 30, retries: int = 3) -> str:
    last_err: Optional[Exception] = None
    for attempt in range(retries):
        try:
            req = urllib.request.Request(
                url,
                headers={"User-Agent": "EchoIME-DictCurator/1.0 (+https://github.com/henlii/echoime)"},
            )
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read().decode("utf-8", errors="ignore")
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            last_err = exc
            if attempt + 1 < retries:
                time.sleep(1.5 * (attempt + 1))
    raise RuntimeError(f"拉取失败 {url}: {last_err}")


def clamp_freq(raw_freq: float, max_freq: int = 100000) -> int:
    if raw_freq <= 0:
        return 3000
    # 默认扩展词频上限保持 100000（避免 THUOCL 专业词压过日常通用词），口语/热词包可按源配置 maxFreq
    val = int(round(raw_freq))
    return max(500, min(max_freq, val))


def parse_source_text(
    text: str,
    fmt: str,
    default_freq: int,
    base_map: Dict[str, str],
    max_freq: int = 100000,
) -> Dict[Tuple[str, str], int]:
    entries: Dict[Tuple[str, str], int] = {}
    in_yaml_body = fmt != "rime_yaml"

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if fmt == "rime_yaml" and not in_yaml_body:
            if line == "...":
                in_yaml_body = True
            continue

        cols = [c.strip() for c in raw_line.rstrip("\r\n").split("\t")]
        if fmt == "tsv":
            if len(cols) < 2:
                continue
            py_raw, word = cols[0], cols[1]
            if not CJK_RE.match(word):
                continue
            py = normalize_pinyin(py_raw, len(word))
            if not py:
                continue
            freq = default_freq
            if len(cols) >= 3 and cols[2]:
                try:
                    freq = clamp_freq(float(cols[2]), max_freq)
                except ValueError:
                    freq = default_freq
        elif fmt == "rime_yaml":
            if len(cols) < 2:
                continue
            word, py_raw = cols[0], cols[1]
            if not CJK_RE.match(word):
                continue
            py = normalize_pinyin(py_raw, len(word))
            if not py:
                continue
            freq = default_freq
            if len(cols) >= 3 and cols[2]:
                try:
                    freq = clamp_freq(float(cols[2].rstrip("%")), max_freq)
                except ValueError:
                    freq = default_freq
        elif fmt == "thuocl":
            parts = line.split()
            if not parts:
                continue
            word = parts[0].strip()
            if not CJK_RE.match(word):
                continue
            py = word_to_pinyin(word, base_map)
            if not py:
                continue
            freq = default_freq
            if len(parts) >= 2:
                try:
                    freq = clamp_freq(float(parts[1]), max_freq)
                except ValueError:
                    freq = default_freq
        else:
            continue

        key = (py, word)
        if key not in entries or freq > entries[key]:
            entries[key] = freq
    return entries


def load_tsv_keys(path: Path) -> Dict[Tuple[str, str], int]:
    if not path.is_file():
        return {}
    return parse_source_text(path.read_text(encoding="utf-8", errors="ignore"), "tsv", 3000, {})


def render_pack_tsv(pack_id: str, name: str, entries: List[Tuple[str, str, int]]) -> bytes:
    lines = [
        f"# EchoIME 分类词库: {name} ({pack_id})",
        "# 格式: 拼音<TAB>词<TAB>频次",
    ]
    for py, word, freq in entries:
        lines.append(f"{py}\t{word}\t{freq}")
    return ("\n".join(lines) + "\n").encode("utf-8")


def curate_pack(
    spec: dict,
    base_map: Dict[str, str],
    fetcher=fetch_text,
) -> List[Tuple[str, str, int]]:
    merged: Dict[Tuple[str, str], int] = {}
    repo_root = Path(__file__).resolve().parent.parent
    for src in spec.get("sources", []):
        fmt = src["format"]
        if fmt == "local_tsv":
            local_path = Path(src["path"])
            if not local_path.is_absolute():
                local_path = repo_root / local_path
            text = local_path.read_text(encoding="utf-8", errors="ignore")
            parse_fmt = "tsv"
        else:
            text = fetcher(src["url"])
            parse_fmt = fmt
        parsed = parse_source_text(
            text=text,
            fmt=parse_fmt,
            default_freq=int(src.get("defaultFreq", 3000)),
            base_map=base_map,
            max_freq=int(src.get("maxFreq", 100000)),
        )
        for k, freq in parsed.items():
            if k not in merged or freq > merged[k]:
                merged[k] = freq

    ranked = sorted(merged.items(), key=lambda kv: (-kv[1], kv[0][1], kv[0][0]))
    max_words = int(spec.get("maxWords", 5000))
    return [(py, word, freq) for (py, word), freq in ranked[:max_words]]


def build_catalog(
    catalog: dict,
    out_dir: Path,
    prev_manifest: Optional[dict],
    prev_packs_dir: Optional[Path],
    base_map: Dict[str, str],
    now_utc: dt.datetime,
    force: bool = False,
    fetcher=fetch_text,
) -> dict:
    out_dir.mkdir(parents=True, exist_ok=True)
    policy = catalog.get("stabilityPolicy", {})
    min_cat_interval = int(policy.get("minCategoryAddIntervalDays", 30))
    max_new_cats = int(policy.get("maxNewCategoriesPerRun", 1))
    min_candidate_words = int(policy.get("minCandidateWordCount", 200))
    min_pack_delta = int(policy.get("minPackChangedWords", 5))
    max_pack_stale = int(policy.get("maxPackStaleDays", 30))

    repo = catalog.get("repo", "henlii/echoime")
    release_tag = catalog.get("releaseTag", "dict-packs-latest")
    now_iso = now_utc.strftime("%Y-%m-%dT%H:%M:%SZ")
    version_str = now_utc.strftime("%Y.%m.%d")

    prev_packs_by_id: Dict[str, dict] = {}
    if prev_manifest:
        for p in prev_manifest.get("packs", []):
            prev_packs_by_id[p["id"]] = p

    # 1. 确定本轮活跃分类列表：始终保留核心分类 + 历史上已晋升的候选分类（绝不自动删除）
    active_specs: List[dict] = list(catalog.get("categories", []))
    active_ids = {s["id"] for s in active_specs}
    candidates = list(catalog.get("candidateCategories", []))
    candidate_by_id = {c["id"]: c for c in candidates}

    for prev_id in prev_packs_by_id:
        if prev_id not in active_ids and prev_id in candidate_by_id:
            active_specs.append(candidate_by_id[prev_id])
            active_ids.add(prev_id)

    # 2. 防频繁变动门控：仅在距上次新增分类满冷却期（默认 30 天）后，最多自动晋升 1 个达标候选分类
    last_cat_added_at = (
        prev_manifest.get("lastCategoryAddedAt", "") if prev_manifest else now_iso
    )
    can_promote = (
        prev_manifest is not None
        and days_between(last_cat_added_at, now_utc) >= min_cat_interval
    )
    promoted_this_run = 0
    if can_promote:
        for cand in candidates:
            if promoted_this_run >= max_new_cats:
                break
            if cand["id"] in active_ids:
                continue
            try:
                entries = curate_pack(cand, base_map, fetcher=fetcher)
            except Exception as exc:
                print(f"[warn] 候选分类 {cand['id']} 拉取跳过: {exc}", file=sys.stderr)
                continue
            if len(entries) >= min_candidate_words:
                active_specs.append(cand)
                active_ids.add(cand["id"])
                promoted_this_run += 1
                last_cat_added_at = now_iso
                print(f"[info] 晋升新热门分类: {cand['id']} ({len(entries)} 词)")

    # 3. 逐个分类整理与防抖版本判断
    manifest_packs: List[dict] = []
    for spec in active_specs:
        pid = spec["id"]
        prev_meta = prev_packs_by_id.get(pid)
        prev_file = (prev_packs_dir / f"{pid}.tsv") if prev_packs_dir else None
        out_file = out_dir / f"{pid}.tsv"

        entries: Optional[List[Tuple[str, str, int]]] = None
        try:
            entries = curate_pack(spec, base_map, fetcher=fetcher)
        except Exception as exc:
            print(f"[warn] 分类 {pid} 拉取失败，尝试保留旧包: {exc}", file=sys.stderr)

        if not entries:
            if prev_meta and prev_file and prev_file.is_file():
                shutil.copy2(prev_file, out_file)
                manifest_packs.append(prev_meta)
                continue
            else:
                print(f"[warn] 分类 {pid} 无可用词条且无旧包，跳过", file=sys.stderr)
                continue

        new_bytes = render_pack_tsv(pid, spec["name"], entries)
        new_sha = sha256_bytes(new_bytes)

        reuse_prev = False
        if not force and prev_meta and prev_file and prev_file.is_file():
            if prev_meta.get("sha256") == new_sha:
                reuse_prev = True
            else:
                prev_keys = set(load_tsv_keys(prev_file).keys())
                new_keys = {(py, w) for py, w, _ in entries}
                delta = len(prev_keys.symmetric_difference(new_keys))
                stale_days = days_between(prev_meta.get("updatedAt", ""), now_utc)
                if delta < min_pack_delta and stale_days < max_pack_stale:
                    reuse_prev = True

        if reuse_prev and prev_meta and prev_file and prev_file.is_file():
            shutil.copy2(prev_file, out_file)
            manifest_packs.append(prev_meta)
            continue

        out_file.write_bytes(new_bytes)
        manifest_packs.append(
            {
                "id": pid,
                "name": spec["name"],
                "description": spec.get("description", ""),
                "defaultEnabled": bool(spec.get("defaultEnabled", False)),
                "version": version_str,
                "updatedAt": now_iso,
                "wordCount": len(entries),
                "size": len(new_bytes),
                "sha256": new_sha,
                "url": f"https://github.com/{repo}/releases/download/{release_tag}/{pid}.tsv",
            }
        )

    manifest = {
        "schemaVersion": int(catalog.get("schemaVersion", 1)),
        "releaseTag": release_tag,
        "updatedAt": now_iso,
        "lastCategoryAddedAt": last_cat_added_at,
        "packs": manifest_packs,
    }
    (out_dir / "dict-manifest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )
    return manifest


def run_self_test() -> None:
    tmp = Path(tempfile.mkdtemp(prefix="echoime_curate_test_"))
    try:
        base_map = {"显眼包": "xian yan bao", "大模型": "da mo xing"}
        fake_sources = {
            "https://mock/hot.tsv": "# comment\nxian yan bao\t显眼包\t30000\nda mo xing\t大模型\t20000\nbad\t123\n",
            "https://mock/cand.tsv": "\n".join(
                f"ce shi\t测试词{chr(0x4e00 + (i % 500))}" for i in range(250)
            )
            + "\n",
        }
        # 生成 250 个合法 3 字中文词
        cand_lines = []
        for i in range(250):
            c1 = chr(0x4E00 + (i % 20))
            c2 = chr(0x4E20 + ((i // 20) % 20))
            cand_lines.append(f"ce shi\t{c1}{c2}\t1000")
        fake_sources["https://mock/cand.tsv"] = "\n".join(cand_lines) + "\n"

        catalog = {
            "schemaVersion": 1,
            "releaseTag": "dict-packs-latest",
            "repo": "henlii/echoime",
            "stabilityPolicy": {
                "minCategoryAddIntervalDays": 30,
                "maxNewCategoriesPerRun": 1,
                "minCandidateWordCount": 200,
                "minPackChangedWords": 5,
                "maxPackStaleDays": 30,
            },
            "categories": [
                {
                    "id": "hotwords",
                    "name": "网络热词",
                    "description": "测试",
                    "defaultEnabled": True,
                    "maxWords": 100,
                    "sources": [{"format": "tsv", "url": "https://mock/hot.tsv", "defaultFreq": 3000}],
                }
            ],
            "candidateCategories": [
                {
                    "id": "cand1",
                    "name": "候选分类1",
                    "description": "测试候选",
                    "defaultEnabled": False,
                    "maxWords": 500,
                    "sources": [{"format": "tsv", "url": "https://mock/cand.tsv", "defaultFreq": 2000}],
                }
            ],
        }

        t0 = dt.datetime(2026, 1, 1, 0, 0, 0, tzinfo=dt.timezone.utc)
        out1 = tmp / "run1"
        m1 = build_catalog(
            catalog, out1, None, None, base_map, t0, fetcher=lambda u: fake_sources[u]
        )
        assert [p["id"] for p in m1["packs"]] == ["hotwords"], m1
        assert m1["packs"][0]["wordCount"] == 2

        # 10 天后且仅改 1 词：不晋升候选分类，也不触发版本抖动
        fake_sources["https://mock/hot.tsv"] += "ban wei\t班味\t30000\n"
        t10 = t0 + dt.timedelta(days=10)
        out2 = tmp / "run2"
        m2 = build_catalog(
            catalog, out2, m1, out1, base_map, t10, fetcher=lambda u: fake_sources[u]
        )
        assert [p["id"] for p in m2["packs"]] == ["hotwords"], "冷却期内不应晋升候选分类"
        assert m2["packs"][0]["sha256"] == m1["packs"][0]["sha256"], "小改动不应触发版本抖动"

        # 31 天后：允许晋升 1 个候选分类，且热词因超期可刷新
        t31 = t0 + dt.timedelta(days=31)
        out3 = tmp / "run3"
        m3 = build_catalog(
            catalog, out3, m2, out2, base_map, t31, fetcher=lambda u: fake_sources[u]
        )
        assert [p["id"] for p in m3["packs"]] == ["hotwords", "cand1"], m3
        assert m3["packs"][0]["wordCount"] == 3
        print("curate-dicts self-test PASSED")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="整理并生成 EchoIME 分类词库与清单")
    parser.add_argument("--catalog", default="scripts/dict-catalog.json")
    parser.add_argument("--output", default="/tmp/echoime-dict-packs")
    parser.add_argument("--prev-manifest", default="")
    parser.add_argument("--prev-packs-dir", default="")
    parser.add_argument("--base-lexicon", default="")
    parser.add_argument("--force", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()

    if args.self_test:
        run_self_test()
        return 0

    catalog = json.loads(Path(args.catalog).read_text(encoding="utf-8"))
    prev_manifest = None
    if args.prev_manifest and Path(args.prev_manifest).is_file():
        prev_manifest = json.loads(Path(args.prev_manifest).read_text(encoding="utf-8"))
    prev_packs_dir = Path(args.prev_packs_dir) if args.prev_packs_dir else None
    base_lexicon = Path(args.base_lexicon) if args.base_lexicon else None

    base_map = load_base_pronunciation_map(base_lexicon)
    now_utc = dt.datetime.now(dt.timezone.utc)
    manifest = build_catalog(
        catalog=catalog,
        out_dir=Path(args.output),
        prev_manifest=prev_manifest,
        prev_packs_dir=prev_packs_dir,
        base_map=base_map,
        now_utc=now_utc,
        force=args.force,
    )
    print(f"Generated {len(manifest['packs'])} packs into {args.output}")
    for p in manifest["packs"]:
        print(f"  - {p['id']}: {p['name']} ({p['wordCount']} words, {p['size']} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
