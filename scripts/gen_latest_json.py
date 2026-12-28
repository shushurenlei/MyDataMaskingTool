#!/usr/bin/env python3
"""生成 Tauri updater 的 latest.json（支持单端先发与多端增量合并）。

用法：
  gen_latest_json.py [--merge-from <existing_latest.json>] <assets_dir> <tag> <version> <notes_file> <output_json>

会在 assets_dir 中查找安装包及其 .sig 文件：
- Windows：*setup.exe + *setup.exe.sig
- macOS：*.app.tar.gz + *.app.tar.gz.sig（universal 构建同时写入 arm64 与 x86_64 键）
若指定 --merge-from 且目标文件与当前 version 一致，则先保留已有平台条目，再覆盖写入本次构建出的平台条目。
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


def parse_args(argv):
    merge_from = None
    pos = []
    i = 0
    while i < len(argv):
        if argv[i] == "--merge-from":
            if i + 1 >= len(argv):
                fail("--merge-from 缺少文件路径参数")
            merge_from = argv[i + 1]
            i += 2
        else:
            pos.append(argv[i])
            i += 1
    if len(pos) != 5:
        fail("参数数量错误")
    return merge_from, pos[0], pos[1], pos[2], pos[3], pos[4]


def main():
    merge_from, assets_dir, tag, version, notes_file, out_json = parse_args(sys.argv[1:])
    norm_version = version.lstrip("v")
    repo = os.environ.get("GITHUB_REPOSITORY", "shushurenlei/MyDataMaskingTool")
    notes = ""
    if os.path.isfile(notes_file):
        notes = open(notes_file, encoding="utf-8").read().strip()

    platforms = {}
    if merge_from and os.path.isfile(merge_from):
        try:
            existing = json.load(open(merge_from, encoding="utf-8"))
            if (
                isinstance(existing, dict)
                and str(existing.get("version", "")).lstrip("v") == norm_version
                and isinstance(existing.get("platforms"), dict)
            ):
                platforms.update(existing["platforms"])
                print(
                    f"已从 {merge_from} 载入同版本({norm_version})已有平台条目: "
                    f"{sorted(platforms.keys())}"
                )
        except Exception as e:
            print(f"警告: 读取已有 latest.json 失败，将重新生成: {e}", file=sys.stderr)

    new_count = 0

    def add(keys, artifact_path, sig_path):
        nonlocal new_count
        name = os.path.basename(artifact_path)
        if not name.isascii() or any(ch.isspace() for ch in name):
            fail(f"更新包文件名含非 ASCII 字符或空白，GitHub Releases 上传后会改名导致 404: {name}")
        url = f"https://github.com/{repo}/releases/download/{quote(tag)}/{quote(name)}"
        signature = open(sig_path, encoding="utf-8").read().strip()
        for key in keys:
            platforms[key] = {"signature": signature, "url": url}
            new_count += 1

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

    if new_count == 0 or not platforms:
        fail("未找到任何可用更新包（.sig + 安装包）")

    payload = {
        "version": norm_version,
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
