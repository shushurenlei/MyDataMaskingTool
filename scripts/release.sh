#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat << 'EOF'
用法:
  1) 正式升版本发版（需工作区干净）:
     scripts/release.sh <版本号> [--skip-test] [更新说明]
     示例: scripts/release.sh 3.1.2 $'- 新增功能 A\n- 修复问题 B'

  2) 日常调试 / 同版本覆盖重发（沿用当前版本号并强推 tag）:
     scripts/release.sh --same [-m "提交说明"] [--skip-test] [更新说明]
     示例（已手动 commit）: scripts/release.sh --same
     示例（一并 commit）  : scripts/release.sh --same -m "fix: 修复某问题"
     说明: 若省略 [更新说明]，将自动保留当前 tag 原有的附注说明。
EOF
}

if [[ $# -lt 1 ]]; then
  usage
  exit 1
fi

MODE="bump"
VERSION=""
COMMIT_MSG=""
SKIP_TEST=0
NOTES=""

if [[ "$1" == "-h" || "$1" == "--help" ]]; then
  usage
  exit 0
fi

if [[ "$1" == "--same" ]]; then
  MODE="same"
  shift
else
  VERSION="${1#v}"
  shift
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    -m|--message)
      if [[ $# -lt 2 ]]; then
        echo "错误: $1 缺少提交说明参数"
        exit 1
      fi
      COMMIT_MSG="$2"
      shift 2
      ;;
    --skip-test)
      SKIP_TEST=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      if [[ -z "$NOTES" ]]; then
        NOTES="$1"
        shift
      else
        echo "错误: 无法识别的多余参数: $1"
        usage
        exit 1
      fi
      ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

run_tests() {
  if [[ "$SKIP_TEST" -eq 1 ]]; then
    echo "已跳过本地 Rust 单元测试 (--skip-test)"
    return 0
  fi
  echo "正在运行本地 Rust 单元测试..."
  (cd tauri-app/src-tauri && cargo test --offline)
}

guard_no_sensitive_staged() {
  local bad
  bad="$(git diff --cached --name-only | grep -E '(^|/)config/rules\.json$|\.docx$' || true)"
  if [[ -n "$bad" ]]; then
    echo "错误: 检测到敏感文件被暂存，已中止提交："
    echo "$bad"
    exit 1
  fi
}

if [[ "$MODE" == "same" ]]; then
  VERSION="$(node -e 'console.log(JSON.parse(require("fs").readFileSync("tauri-app/src-tauri/tauri.conf.json","utf8")).version)')"
  if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "错误: tauri.conf.json 中的版本号无效 ($VERSION)"
    exit 1
  fi
  TAG="v${VERSION}"

  run_tests

  if [[ -n "$(git status --porcelain)" ]]; then
    if [[ -z "$COMMIT_MSG" ]]; then
      echo "错误: 工作区有未提交的改动，请先 git commit，或传入 -m \"提交说明\" 一并提交"
      exit 1
    fi
    git add -A
    guard_no_sensitive_staged
    git commit -m "$COMMIT_MSG"
  fi

  if [[ -z "$NOTES" ]]; then
    if [[ "$(git cat-file -t "refs/tags/${TAG}" 2>/dev/null || true)" == "tag" ]]; then
      NOTES="$(git tag -l --format='%(contents)' "${TAG}" | sed -e 's/[[:space:]]*$//')"
    fi
  fi
  if [[ -z "$NOTES" ]]; then
    NOTES="- $(git log -1 --pretty=%s)"
  fi

  TMP_MSG="$(mktemp)"
  trap 'rm -f "$TMP_MSG"' EXIT
  printf '%s\n' "$NOTES" > "$TMP_MSG"
  git tag -f -a "$TAG" -F "$TMP_MSG"

  git push origin HEAD
  git push --force origin "refs/tags/${TAG}"

  echo ""
  echo "已按当前版本 ${TAG} 重新推送，GitHub Actions 正在编译并覆盖发布："
  echo "https://github.com/shushurenlei/MyDataMaskingTool/actions"
  exit 0
fi

# ---- 正式升版本模式 ----
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "错误: 版本号格式无效 ($VERSION)，请使用语义化版本号"
  exit 1
fi

TAG="v${VERSION}"

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "错误: 本地标签 $TAG 已存在（如需覆盖当前版本，请使用 scripts/release.sh --same）"
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "错误: 工作区有未提交的改动，请先 git commit 后再执行正式发版"
  exit 1
fi

run_tests

# 同步版本号：tauri.conf.json、Cargo.toml、Cargo.lock、窗口标题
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
guard_no_sensitive_staged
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
