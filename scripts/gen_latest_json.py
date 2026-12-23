#!/usr/bin/env python3
"""生成 Tauri updater 的 latest.json。

用法：
  gen_latest_json.py <assets_dir> <tag> <version> <notes_file> <output_json>

会在 assets_dir 中查找安装包及其 .sig 文件：
- Windows：*setup.exe + *setup.exe.sig
- macOS：*.app.tar.gz + *.app.tar.gz.sig（universal 构建同时写入 arm64 与 x86_64 键）
生成的 URL 指向当前 tag 的 GitHub Release 下载地址。
"""
import json
import os
import sys
from datetime import datetime, timezone
from urllib.parse import quote


def fail(msg):
    print(f"gen_latest_json: {msg}", file=sys.stderr)
    sys.exit(1)


def find_sig(assets_dir, suffix):
    hits = []
    for root, _dirs, files in os.walk(assets_dir):
        for fn in sorted(files):
            if fn.endswith(suffix):
                hits.append(os.path.join(root, fn))
    return hits


def main():
    if len(sys.argv) != 6:
        fail("参数数量错误")
    assets_dir, tag, version, notes_file, out_json = sys.argv[1:6]
    repo = os.environ.get("GITHUB_REPOSITORY", "shushurenlei/MyDataMaskingTool")
    notes = ""
    if os.path.isfile(notes_file):
        notes = open(notes_file, encoding="utf-8").read().strip()

    platforms = {}

    def add(keys, artifact_path, sig_path):
        name = os.path.basename(artifact_path)
        if not name.isascii() or any(ch.isspace() for ch in name):
            fail(f"更新包文件名含非 ASCII 字符或空白，GitHub Releases 上传后会改名导致 404: {name}")
        url = f"https://github.com/{repo}/releases/download/{quote(tag)}/{quote(name)}"
        signature = open(sig_path, encoding="utf-8").read().strip()
        for key in keys:
            platforms[key] = {"signature": signature, "url": url}

    # Windows NSIS
    for sig in find_sig(assets_dir, "setup.exe.sig"):
        exe = sig[:-4]
        if os.path.isfile(exe):
            add(["windows-x86_64-nsis", "windows-x86_64"], exe, sig)

    # macOS universal app.tar.gz
    for sig in find_sig(assets_dir, ".app.tar.gz.sig"):
        archive = sig[:-4]
        if os.path.isfile(archive):
            add(
                [
                    "darwin-aarch64-app",
                    "darwin-x86_64-app",
                    "darwin-aarch64",
                    "darwin-x86_64",
                ],
                archive,
                sig,
            )

    if not platforms:
        fail("未找到任何可用更新包（.sig + 安装包）")

    payload = {
        "version": version.lstrip("v"),
        "notes": notes,
        "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "platforms": platforms,
    }
    with open(out_json, "w", encoding="utf-8") as f:
        json.dump(payload, f, ensure_ascii=False, indent=2)
    print(f"已生成 {out_json}:")
    print(json.dumps(payload, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
