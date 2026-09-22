# 离线批量脱敏工具 — 实现方案

> 目标：纯本地离线、不可逆、批量把文档内公司名称替换为代号，供内审导入 AI 辅助分析防泄密。
> 开发机：macOS（Python 直接跑，做功能验证）；交付机：Windows（PyInstaller 打 EXE 真机验证）。

## 一、技术选型

| 关注点 | 选型 | 理由 |
|---|---|---|
| 语言 | Python 3.10+ | 生态成熟、跨平台、docx/xlsx/pdf 纯本地库齐全 |
| Word | `python-docx` | 纯本地，遍历段落/表格/run |
| Excel | `openpyxl` | 纯本地，读改 .xlsx 单元格 |
| PDF | `PyMuPDF(fitz)` | 纯本地，search_for+redact+insert 原地替换保留版式 |
| TXT | 内置 `io` | 无依赖 |
| GUI | `pywebview` | 用 HTML/CSS/JS 做界面，表现力好，Python 仍是处理核心。早期方案 `tkinter` 因界面表现力受限已弃用（见 4.5） |
| 打包 | `pyinstaller` | Windows 上打 EXE；macOS 仅供开发验证 |
| 日志 | 内置 `logging` + CSV/JSON | 留痕可导出 |

> 许可提示：PyMuPDF 为 AGPL，内审内部使用可接受；若需规避，备选 `pikepdf`（BSD），但 PDF 文本替换能力弱于 PyMuPDF。

## 二、跨平台开发与 Windows 验证流程

核心约束：PyInstaller **不能在 macOS 交叉打包 Windows EXE**。因此分工如下：

```
macOS（开发+功能验证）          Windows（打包+交付验证）
─────────────────────          ───────────────────────
1. 写代码 / 单测                1. git clone / U盘拷贝代码
2. python3 main.py 跑 GUI      2. pip install -r requirements.txt
3. 用 samples/ 样本验证         3. python main.py 冒烟跑通
   docx/xlsx/pdf/txt 脱敏效果   4. 双击 build_exe.bat 打包 EXE
4. 提交代码（git/U盘）  ──────► 5. 用真实内审样本验证 EXE
                                6. 按验证清单逐项确认
```

为降低 Windows 机器准备成本，提供：`requirements.txt`、`build_exe.bat`、`samples/` 样本、`docs/verify_checklist.md` 验证清单。Windows 端零额外配置即可打包。

## 三、目录结构

```
脱敏工具/
├─ scripts/parse_mapping.py      # 映射表解析（已实现）
├─ config/rules.json             # 别名→代号规则（已生成，长串优先）
├─ docs/
│  ├─ conflicts.md               # 冲突报告（已生成）
│  ├─ implementation_plan.md     # 本文件
│  └─ verify_checklist.md        # Windows 验证清单（待补）
├─ src/desensitize/
│  ├─ __init__.py
│  ├─ engine.py                  # 替换引擎（核心）
│  ├─ mapping.py                 # 规则加载/校验
│  ├─ processors/
│  │  ├─ base.py                 # Processor 基类 + 异常
│  │  ├─ docx_proc.py
│  │  ├─ xlsx_proc.py
│  │  ├─ pdf_proc.py
│  │  └─ txt_proc.py
│  ├─ batch.py                   # 批量遍历/目录结构保留
│  ├─ logger.py                  # 处理日志
│  ├─ webapp.py                  # pywebview 后端
│  └─ web/index.html             # 前端界面
├─ main.py                       # 入口（PyInstaller 入口）
├─ requirements.txt
├─ build_exe.bat                 # Windows 打包脚本
├─ samples/                      # 验证样本（含多格式）
└─ tests/                        # 引擎正确性单测
```

## 四、核心模块设计

### 4.1 替换引擎 `engine.py`（最关键）

```python
import re

class Engine:
    """别名→代号替换引擎：长串优先、大小写不敏感、单遍不回扫。"""
    def __init__(self, rules):
        # rules 已按 alias 长度降序，保证交替里长串在前优先匹配
        self._code_map = {r["alias"]: r["code"] for r in rules}
        alt = "|".join(re.escape(r["alias"]) for r in rules)
        self._re = re.compile(alt, re.IGNORECASE)

    def apply(self, text: str) -> str:
        if not text:
            return text
        return self._re.sub(lambda m: self._code_map[m.group()], text)
```

正确性保证（对应需求文档三个风险点）：
1. **长串优先**：rules 按 alias 长度降序，正则交替里长串在前，同一起始位置优先命中长串（"某某科技深圳分公司"优先于"某某"）。
2. **大小写不敏感**：`re.IGNORECASE` 命中英文别名的大小写变体。
3. **不二次误命中**：`re.sub` 单遍扫描原文，替换进来的代号文本不会被回扫，代号即使含别名子串也安全，无需占位符两遍法。

### 4.2 格式处理器 `processors/`

统一接口：`process(src_path, dst_path, engine) -> ProcessResult`，异常不中断批量。

| 格式 | 处理方式 | 备注 |
|---|---|---|
| `.docx` | 遍历 paragraph.runs + table 单元格，跨 run 聚合文本替换 | 段落级聚合替换保证脱敏成功，保留段落级格式 |
| `.xlsx` | 遍历 sheet/cell，对字符串单元格 `engine.apply` | 数值/公式单元格跳过 |
| `.pdf` | PyMuPDF 逐页 `search_for` → `add_redact_annot` → `apply_redactions` → `insert_text` 原位写代号 | 可编辑文本 PDF；扫描件 PDF 跳过记日志（不算 bug） |
| `.txt` | 读写 + `engine.apply` | 按 UTF-8/GBK 自动探测编码 |

异常处理：加密/损坏文件捕获异常 → 标记 `SKIPPED` → 记日志，不中断后续。

### 4.3 批量处理 `batch.py`

- 模式一单文件、模式二递归目录。
- 输出到指定目录，**保留原相对目录结构**，**不覆盖原文件**，**格式不变**。
- 调用各 processor，收集每文件状态进日志。

### 4.4 日志 `logger.py`

记录：处理时间、文件路径、状态(成功/跳过/失败)、原因。
每次脱敏结束后自动落盘到程序同级 `logs/年月日_时分秒.csv`（utf-8-sig，Excel 可直接打开），
界面同时实时展示，另有「打开日志目录」与「另存日志到…」。

### 4.5 GUI `webapp.py`（pywebview）

pywebview 开一个原生窗口，窗口里跑 HTML/JS 前端，通过 `window.pywebview.api.*`
调用 Python 后端；文档处理仍走 engine/batch/processors，能力不变。
前端内联在 `src/desensitize/web/index.html`，不引任何 CDN，全程离线。

界面分区（对应需求五项）：
1. 映射表导入/预览/录入（加载 `rules.json`，5 列表格，双击编辑、增删行、另存配置）
2. 待处理文件/文件夹选择
3. 输出目录选择
4. 开始脱敏 + 实时进度条/计数
5. 日志展示 + 打开日志目录 + 另存日志到…

> 早期版本是 `app.py`（tkinter），界面表现力有限，已删除。

## 五、打包与交付

Windows 构建见 `build_exe.bat`（本地）或 `.github/workflows/build-windows.yml`
（GitHub Actions，windows-latest）。核心命令：

```bat
pyinstaller --noconfirm --clean --onedir --windowed ^
  --name 脱敏工具 ^
  --paths src ^
  --add-data "src\desensitize\web;web" ^
  --collect-all webview ^
  --hidden-import clr ^
  main.py
```

产物 `dist\脱敏工具\` 即绿色版（文件夹），压缩即分发；如需单文件改 `--onefile`。

映射表刻意不打包进 EXE（含真实公司名），运行时从 EXE 同级 `config\rules.json` 读取。

## 六、验证策略

| 层级 | 内容 | 环境 |
|---|---|---|
| L0 单测 | engine 长串优先/大小写/跨 run/不二次命中 | macOS |
| L1 回归 | 各格式样本脱敏前后 diff，确认无残留名称 | macOS |
| L2 集成 | 批量目录处理、目录结构保留、日志完整 | macOS |
| L3 交付 | EXE 在 Windows 真机运行，真实内审样本验证 | Windows |

## 七、遗留待确认

1. 配置文件 `pan_alias_code` 字段：横跨多行、代号不同的泛称，需人工指定代表代号。
2. PDF 版式：可编辑 PDF redact+insert 会有小幅版式变化是否可接受；扫描件 PDF 一期跳过（需求已确认不算 bug）。
3. `.docx` 跨 run 聚合替换可能丢失 run 内局部格式（如局部加粗），脱敏场景优先保证"替换成功"，是否认可此取舍。
