# 构建说明

本工具开发在 macOS 上完成，**PyInstaller 无法跨平台编译**，EXE 必须在 Windows 上构建。
两条路，任选：

| 方式 | 需要什么 | 适合 |
|---|---|---|
| **A. GitHub Actions** | GitHub 账号 | 手边没有 Windows 机器 |
| **B. 本地 Windows** | 一台 Windows + Python | 代码和数据不出内网 |

---

## ⚠️ 关于映射表的约定

`config/rules.json` 含**真实公司全名**，是本工具要保护的对象，因此：

- **不进代码仓库**（已在 `.gitignore` 里）
- **不打包进 EXE**
- 改为运行时从 **EXE 同级的 `config\rules.json`** 读取（程序会优先找它）

构建脚本会在产物里**预建好 `config\` 和 `logs\` 两个目录**，
所以解压后直接把你的 `rules.json` 放进 `脱敏工具\config\` 就能用，
**不需要先运行一次程序**。目录里预置的 `说明.txt` 与 `rules.example.json`
只是说明和格式示例（公司名均虚构），可以删。

---

## 方式 A：GitHub Actions

### 前置

仓库必须是 **Private**。除了代码，仓库里还有工具本身的用途说明，也属于内部信息。

### 步骤

1. 把代码推到私有仓库（**不要**把 `config/rules.json` 推上去）
2. 仓库页面 → **Actions** → 左侧选「构建 Windows 绿色版」→ **Run workflow**
3. 跑完（约 3–5 分钟）点进那次运行，页面底部 **Artifacts** 下载 `脱敏工具-windows.zip`
4. 解压后把 `rules.json` 放进 `脱敏工具\config\`（目录已预建好）

工作流会自动跑单元测试，测试不过就不会出产物。

### 换 Python 版本

改 `.github/workflows/build-windows.yml` 里的 `python-version` 即可。

---

## 方式 B：本地 Windows 构建

### 前置

| 项 | 要求 |
|---|---|
| Python | 3.10 以上，推荐 **3.11 / 3.12**（各依赖 wheel 最全） |
| WebView2 运行时 | Win11 自带；Win10 一般随 Edge 已装。缺失时到微软官网搜 “WebView2 Runtime” 装 Evergreen 版 |
| 网络 | **仅构建时需要**（pip 装依赖）。程序运行时全程离线，不发任何网络请求 |

### 步骤

把项目拷到 Windows 机器（路径**不要有空格或特殊字符**），双击：

```bat
build_exe.bat
```

脚本做四件事：装依赖 → 打包 → **在产物里预建 `config\` 与 `logs\` 目录** → 提示产物位置。

产物在 `dist\脱敏工具\`，双击 `脱敏工具.exe` 运行。

---

## 脱敏日志在哪

EXE **同级**的 `logs\` 目录，每次脱敏生成一个 `年月日_时分秒.csv`
（如 `20260922_104530.csv`）。界面里「打开日志目录」按钮可直接跳过去。

> 刻意没用 PyInstaller 的临时解包目录存日志 —— 那个目录程序退出就被清理。

## 分发

`dist\脱敏工具\` 整个压缩后拷到任何 Windows 机器直接可用，
**目标机器不需要装 Python**。

若要对外分发，先把产物里的 `config\rules.json` 删掉（那是你放进去的真实映射表）。
预置的 `说明.txt` 与 `rules.example.json` 不含真实信息，可以留着。

---

## 出问题怎么看

打包脚本用了 `--windowed`（运行时不弹黑窗），**出错时界面上看不到任何提示**。
排查时把它去掉重打一次，就会弹出控制台显示报错：

```bat
pyinstaller --noconfirm --clean --onedir --name 脱敏工具_调试 ^
  --paths src ^
  --add-data "src\desensitize\web;web" ^
  --collect-all webview ^
  --hidden-import clr ^
  main.py
```

---

## 验证清单

1. `脱敏工具.exe` 能启动，界面正常显示
2. ① 映射配置表显示 5 列（序号/公司名称/公司简称/代号/备注）且有内容
   - 若是空的：把 `config/rules.json` 放到 EXE 同级 `config\`，或点「选择文件」加载
3. 生成测试文档：`python scripts\make_test_docs.py`（输出到 `test_docs\`）
4. ② 选文件夹 `test_docs` → ③ 选输出目录 → ④ 开始脱敏
5. ⑤ 日志表格有记录、状态为「成功」，文件数对得上
6. `logs\` 下生成了 CSV，双击能用 Excel 打开且中文不乱码
7. 打开输出的 docx / xlsx / txt / pdf，确认排版正常、公司名已替换成代号
8. **坏文件测试**：复制个 txt，改名成 `坏文件.docx` 丢进目录，
   确认日志记「失败」并带原因（不是「跳过」）

## macOS 上已经验证过的

- 单元测试 6/6 通过
- 四种格式端到端，别名残留 **0**
- PDF：整行重排（不留空洞、后续文字跟着左移）+ 中西文分段字体（`NK公司` 不散成 `N K 公司`）
- 六个失败场景：损坏文件 / 只读输出目录 / 输入路径不存在 / 中途崩溃 / 扫描件 / 不支持格式
- PyInstaller 参数试打通过；产物**移出源码目录后仍能运行**；中文 `--name` 可用

## 目录内容

```
main.py                      程序入口
requirements.txt             依赖清单
build_exe.bat                本地 Windows 构建脚本
.github/workflows/           GitHub Actions 工作流
config/rules.example.json    映射表格式示例（虚构公司名）
config/说明.txt              给使用者看的放置说明
src/desensitize/             程序源码
  ├── engine.py              替换引擎（长串优先、大小写不敏感、不二次命中）
  ├── mapping.py             映射表读写
  ├── batch.py               批量调度
  ├── logger.py              日志
  ├── webapp.py              pywebview 后端
  ├── web/index.html         前端界面
  └── processors/            docx / xlsx / pdf / txt 各格式处理器
scripts/make_test_docs.py    生成测试文档
tests/test_engine.py         引擎单元测试
```