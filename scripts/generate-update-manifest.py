#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
"""根据发布产物自动计算 SHA-256 与文件大小，生成双端统一 update-manifest.json。"""
import argparse
import datetime
import hashlib
import json
import os
import sys
import urllib.request


def sha256_file(path: str) -> tuple[str, int]:
    h = hashlib.sha256()
    size = 0
    with open(path, "rb") as f:
        while True:
            chunk = f.read(65536)
            if not chunk:
                break
            h.update(chunk)
            size += len(chunk)
    return h.hexdigest(), size


def load_existing_manifest(source: str) -> dict:
    src = source.strip()
    if not src:
        return {}
    try:
        if src.startswith("http://") or src.startswith("https://"):
            req = urllib.request.Request(
                src,
                headers={
                    "User-Agent": "EchoIME-Release-Manifest-Builder",
                    "Cache-Control": "no-cache",
                },
            )
            with urllib.request.urlopen(req, timeout=15) as resp:
                data = json.loads(resp.read().decode("utf-8"))
        elif os.path.isfile(src):
            with open(src, "r", encoding="utf-8") as f:
                data = json.load(f)
        else:
            return {}
        return data if isinstance(data, dict) else {}
    except Exception as exc:
        print(f"Warning: failed to load --merge-from ({src}): {exc}", file=sys.stderr)
        return {}


def main() -> int:
    ap = argparse.ArgumentParser(description="Generate EchoIME update-manifest.json")
    ap.add_argument("--version", default="", help="Fallback semver version, e.g. 0.4.0")
    ap.add_argument("--windows-version", default="", help="Windows version override")
    ap.add_argument("--android-version-name", default="", help="Android versionName override")
    ap.add_argument("--android-version-code", type=int, default=0)
    ap.add_argument("--notes", default="")
    ap.add_argument("--notes-file", default="", help="Optional UTF-8 file for release notes")
    ap.add_argument(
        "--merge-from",
        default="",
        help="Optional existing manifest path or URL to preserve untouched platform sections",
    )
    ap.add_argument("--windows-exe", default="")
    ap.add_argument("--windows-url", default="")
    ap.add_argument(
        "--android-apk",
        action="append",
        default=[],
        help="Format: abi=local_path=download_url",
    )
    ap.add_argument("--output", required=True)
    args = ap.parse_args()

    notes = args.notes
    if args.notes_file and os.path.isfile(args.notes_file):
        with open(args.notes_file, "r", encoding="utf-8") as f:
            notes = f.read().strip()

    base = load_existing_manifest(args.merge_from)
    manifest: dict = {
        "schemaVersion": 1,
        "publishedAt": datetime.datetime.now(datetime.timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        ),
    }
    for key in ("windows", "android"):
        if isinstance(base.get(key), dict):
            manifest[key] = base[key]

    if args.windows_exe and os.path.isfile(args.windows_exe):
        win_ver = (args.windows_version or args.version).lstrip("vV").strip()
        if not win_ver:
            raise SystemExit("Missing --windows-version (or --version) for Windows artifact")
        digest, size = sha256_file(args.windows_exe)
        manifest["windows"] = {
            "version": win_ver,
            "url": args.windows_url,
            "sha256": digest,
            "size": size,
            "notes": notes,
        }

    apks: dict = {}
    for spec in args.android_apk:
        parts = spec.split("=", 2)
        if len(parts) != 3:
            raise SystemExit(f"Invalid --android-apk format: {spec}")
        abi, path, url = parts
        if os.path.isfile(path):
            digest, size = sha256_file(path)
            apks[abi] = {"url": url, "sha256": digest, "size": size}

    if apks and args.android_version_code > 0:
        and_ver = (args.android_version_name or args.version).lstrip("vV").strip()
        if not and_ver:
            raise SystemExit("Missing --android-version-name (or --version) for Android artifact")
        manifest["android"] = {
            "versionCode": args.android_version_code,
            "versionName": and_ver,
            "notes": notes,
            "apks": apks,
        }

    os.makedirs(os.path.dirname(os.path.abspath(args.output)), exist_ok=True)
    with open(args.output, "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(f"Generated {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
