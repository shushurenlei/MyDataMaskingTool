# 离线批量脱敏工具

纯本地离线、不可逆的批量文档脱敏工具：把文档内公司名称（全称/简称/惯用称呼）统一替换为固定代号，供内审导入 AI 辅助分析时防泄密。全程无联网、无还原。

## 功能

- 支持 `.docx` / `.xlsx` / `.pdf`(可编辑文本) / `.txt`
- 单文件或整文件夹递归批量处理，保留原目录结构，不覆盖原文件，格式不变
- 全文智能匹配：长串优先、大小写不敏感、不二次误命中
- 加密/损坏/扫描件 PDF 自动跳过并记日志，不中断
- 日志记录处理时间/路径/状态/命中数/原因，可导出 CSV

## 目录结构

```
脱敏工具/
├─ main.py                  # 入口（GUI）
├─ requirements.txt
├─ build_exe.bat            # Windows 打包脚本
├─ config/rules.json        # 别名→代号映射规则（54条，长串优先）
├─ scripts/
│  ├─ parse_mapping.py      # 从原 docx 解析生成 rules.json + 冲突报告
│  ├─ make_samples.py       # 生成验证样本
│  └─ verify_run.py         # 端到端验证（脱敏+残留检查）
├─ src/desensitize/
│  ├─ engine.py             # 替换引擎（核心）
│  ├─ mapping.py            # 规则加载
│  ├─ batch.py              # 批量处理
│  ├─ logger.py             # 日志
│  ├─ webapp.py             # pywebview 后端
│  ├─ web/index.html        # 前端界面
│  └─ processors/           # docx/xlsx/pdf/txt 处理器
├─ samples/                 # 验证样本
└─ tests/test_engine.py     # 引擎单测
```

## macOS 开发验证

```bash
python3 -m venv .venv
.venv/bin/pip install -r requirements.txt

# 1) 引擎单测
python3 -m unittest tests.test_engine

# 2) 生成样本并端到端验证
.venv/bin/python scripts/make_samples.py
.venv/bin/python scripts/verify_run.py

# 3) 启动 GUI
.venv/bin/python main.py
```

## Windows 打包交付

PyInstaller 不能在 macOS 交叉打包 Windows EXE，需在 Windows 机器执行：

```bat
cd 脱敏工具
pip install -r requirements.txt
build_exe.bat
```

产物在 `dist\脱敏工具\`，压缩即绿色版分发。

## 映射配置

- 规则文件 `config/rules.json`，由 `scripts/parse_mapping.py` 从原始映射表 docx 生成。
- 共用前缀泛称（一个简称横跨多行、对应多个代号，光看别名无法唯一确定归属）的
  代表代号写在配置文件 `config/rules.json` 的 `pan_alias_code` 字段里，改完重新加载配置即生效。
- GUI 内也可手动选择其它 JSON 规则文件加载。

## 已知限制（非 bug）

- 扫描件/图片型 PDF 无可编辑文本，自动跳过并记日志（需求已确认不计入 bug）。
- PDF 脱敏用 redact 擦原名 + 原位插入代号，代号字号固定 9，版式可能小幅变化。
- Word 段落级聚合替换，可能丢失 run 级局部格式（局部加粗），保证脱敏成功优先。
- PDF 中超长公司名跨行换行时，长串可能无法整体匹配，会回退到短名替换（仍可脱敏，但代号归属可能取母体）。
