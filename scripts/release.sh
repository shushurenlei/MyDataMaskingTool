#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-}"
NOTES="${2:-}"

if [[ -z "$VERSION" ]]; then
  echo "用法: scripts/release.sh <版本号> [更新说明]"
  echo "示例: scripts/release.sh 3.1.0"
  echo "示例: scripts/release.sh 3.1.0 \$'- 新增通用规则包自定义\\n- 新增自动更新'"
  exit 1
fi

VERSION="${VERSION#v}"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "错误: 版本号格式无效 ($VERSION)，请使用语义化版本号"
  exit 1
fi

TAG="v${VERSION}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "错误: 本地标签 $TAG 已存在"
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "错误: 工作区有未提交的改动，请先 git commit 后再执行发版"
  exit 1
fi

# 同步版本号：tauri.conf.json、Cargo.toml、窗口标题
node -e '
const fs = require("fs");
const v = process.argv[1];
const confPath = "tauri-app/src-tauri/tauri.conf.json";
const conf = JSON.parse(fs.readFileSync(confPath, "utf8"));
conf.version = v;
if (conf.app && Array.isArray(conf.app.windows)) {
  for (const w of conf.app.windows) {
    if (typeof w.title === "string") {
      w.title = w.title.replace(/v\d+\.\d+\.\d+/, "v" + v);
    }
  }
}
fs.writeFileSync(confPath, JSON.stringify(conf, null, 2) + "\n");
const cargoPath = "tauri-app/src-tauri/Cargo.toml";
let cargo = fs.readFileSync(cargoPath, "utf8");
cargo = cargo.replace(/^version = ".*"$/m, `version = "${v}"`);
fs.writeFileSync(cargoPath, cargo);

const lockPath = "tauri-app/src-tauri/Cargo.lock";
let lock = fs.readFileSync(lockPath, "utf8");
lock = lock.replace(
  /(name = "desensitize-tool"\nversion = ")[^"]*(")/,
  `$1${v}$2`
);
fs.writeFileSync(lockPath, lock);
' "$VERSION"

git add tauri-app/src-tauri/tauri.conf.json tauri-app/src-tauri/Cargo.toml tauri-app/src-tauri/Cargo.lock
git commit -m "chore(release): ${TAG}"

if [[ -n "$NOTES" ]]; then
  git tag -a "$TAG" -m "$NOTES"
else
  git tag "$TAG"
fi

git push origin HEAD
git push origin "$TAG"

echo ""
echo "已推送 ${TAG}，GitHub Actions 正在自动编译并发布："
echo "https://github.com/shushurenlei/MyDataMaskingTool/actions"
