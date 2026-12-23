# 离线批量脱敏工具（Rust + Tauri v2）

纯本地离线的批量文档脱敏桌面工具：把文档里的公司名称、银行账号、地址电话、人名、证件号、手机号等敏感内容替换为代号或掩码，全程不联网、不上传，支持 Windows 与 macOS。

> 本仓库只包含程序代码与通用规则包，**不再内置任何公司映射表**。映射表由用户通过界面导入或录入，保存在用户本机（默认 `config/rules.json`）。

## 功能

- 支持 `.docx` / `.xlsx` / `.pptx` / `.pdf`（可编辑文本）/ `.txt` / `.csv` / `.md`
- 单文件或整文件夹递归批量处理，保留目录结构、不覆盖原文件、格式不变
- 映射表驱动的全文替换：长串优先、大小写不敏感、单遍不回扫、泛称消歧
- 三档保密等级：
  - 一级：可逆 + 还原钥匙（内置敏感字段规则 + 自定义关键词 + Excel 按列策略）
  - 二级：公司/银行/其他映射 + 离线中文人名识别
  - 三级：仅替换公司主体名称
- 通用规则包（`config/patterns.json`）用户可自定义：
  - 占位符模板（代号格式、默认前缀、人名前缀、尾号后缀、尾号长度）
  - 识别规则（关键词/正则、优先级、捕获组、整词匹配、校验器 `cn_id`/`luhn`/`digits`、上下文词、忽略词）
  - 替换动作（可逆/不可逆代号、掩码保留前后缀、固定占位符、删除）
  - 人名识别配置（启用开关、非人名词、单姓、复姓）
- 处理前审阅：扫描命中项，取消勾选即可保留原文不脱敏
- 处理完成后残留复查，可选“有残留时拒绝输出”
- 可清理 docx/xlsx/pptx 元数据（作者、公司、标题等）
- 一键还原：粘贴文本还原 + 批量文件还原
- 日志记录（时间/路径/状态/命中数/原因），自动保存 CSV
- 启动诊断日志与崩溃弹窗（Windows 无控制台场景可排查）

## 目录结构

```
脱敏工具/
├─ config/
│  ├─ patterns.json          # 通用规则包（内置默认值，用户可改）
│  ├─ rules.example.json     # 映射表格式示例（虚构占位数据）
│  └─ 说明.txt
├─ scripts/诊断启动.bat      # Windows 环境诊断脚本
├─ tauri-app/
│  ├─ web/index.html         # 前端界面（无 CDN，全程离线）
│  └─ src-tauri/
│     ├─ src/                # Rust 后端（engine/rules/mapping/processors/...）
│     ├─ tests/core_tests.rs # 核心单测
│     ├─ tauri.conf.json
│     └─ Cargo.toml
└─ .github/workflows/build-tauri.yml  # Windows & macOS 构建/发版
```

## 本地开发

需要 Rust 工具链（stable）。在 `tauri-app/src-tauri` 下：

```bash
cargo test --release     # 运行核心单测
cargo build --release    # 编译可执行文件
```

### 发版与自动更新

1. 在仓库 Secrets 配置 `TAURI_SIGNING_PRIVATE_KEY`（`npx @tauri-apps/cli@2 signer generate` 生成密钥对，公钥已写入 `tauri.conf.json` 的 `plugins.updater.pubkey`）。当前密钥未设置密码，因此无需配置 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`；如改用带密码的密钥，再在 workflow 中补上该环境变量。
2. 执行发版脚本（内置 `cargo test --offline` 前置校验）：
   - 正式升版：`scripts/release.sh 3.1.2 "更新说明"`（同步版本号、提交、打新 tag 并推送）
   - 同版本覆盖重发（日常调试）：`scripts/release.sh --same -m "提交说明" ["更新说明"]`（沿用当前版本号并强推 tag，省略更新说明时自动保留原 tag 附注）
3. GitHub Actions 自动完成：
   - 运行 `cargo test --release`
   - 用 `cargo tauri build` 并行构建 Windows NSIS 安装包（`MyDataMaskingTool_<版本>_x64-setup.exe`）与 macOS 通用镜像（`MyDataMaskingTool_<版本>_universal.dmg`），并生成签名更新包与 `latest.json`
   - 统一发布到 GitHub Releases（用户安装一次后，后续均通过应用内自动更新升级）

应用启动后会静默读取 `https://github.com/shushurenlei/MyDataMaskingTool/releases/latest/download/latest.json`（10 秒超时，离线环境自动静默跳过），发现新版本时在顶部弹出更新横幅并高亮右上角入口；校验签名后可一键下载安装并重启。也可在更新弹窗中关闭自动检查。脱敏与还原主流程全程纯离线。

## 映射配置

- 映射表文件默认保存在本机用户数据目录（Windows 为 `%APPDATA%\desensitize-tool\config\rules.json`，macOS 为 `~/Library/Application Support/desensitize-tool/config/rules.json`），与程序安装目录隔离，升级或自动更新不会覆盖；首次启动为空表。
- 可在「规则管理 → 公司映射表」中下载 Excel 模板、导入 Excel / CSV / JSON（支持覆盖或追加去重）、从 Excel/WPS 批量粘贴、导出 Excel/JSON 或逐行编辑，导入后自动保存到本机。
- 映射表格式与旧版 `version: 5` 兼容（`rows` / `banks` / `others` / `pan_alias_code`）。
- 映射表属于敏感数据，**不要提交到代码仓库**；`.gitignore` 已忽略 `config/rules.json`。
- 通用规则包 `config/patterns.json` 不含任何真实公司信息，可随版本分发，也可由用户覆盖。

## 已知限制

- 扫描件/图片型 PDF 无可编辑文本，自动跳过并记日志。
- PDF 脱敏采用擦除后重排，版式可能小幅变化。
- docx/pptx 段落级聚合替换，可能丢失 run 级局部格式（局部加粗等）。
- PDF 超长公司名跨行换行时，长串可能回退到短名替换。
- 自动识别是概率性的，处理完成后建议人工复核。
