@echo off
chcp 65001 >nul
REM 离线批量脱敏工具 Windows 打包脚本
REM 用法：在 Windows 机器上，cd 到项目根目录后双击运行
REM 前置：Windows 需有 WebView2 运行时（Win11 自带；Win10 一般随 Edge 已装，
REM       缺失时到微软官网搜 "WebView2 Runtime" 安装 Evergreen 版）

echo === 1. 安装依赖 ===
pip install -r requirements.txt
if errorlevel 1 (echo 依赖安装失败 & pause & exit /b 1)

echo === 2. 打包 EXE (绿色版文件夹) ===
REM --paths src  双保险。PyInstaller 6.x 实测能自动解析 main.py 里的
REM              sys.path.insert 并找到 desensitize 包，显式指定可防换版本踩坑。
REM --add-data "源;目标"   打包后落在 _MEIPASS 下
REM              前端 HTML -> _MEIPASS\web\index.html（webapp._web_index_path 读取）
REM 注意：映射表刻意不打包进 EXE（含真实公司名，不进代码仓库也不进安装包），
REM       改由第 3 步放到 EXE 同级，程序启动时会优先读它。
pyinstaller --noconfirm --clean --onedir --windowed ^
  --name 脱敏工具 ^
  --paths src ^
  --add-data "src\desensitize\web;web" ^
  --collect-all webview ^
  --hidden-import clr ^
  main.py
if errorlevel 1 (echo 打包失败 & pause & exit /b 1)

echo === 3. 放置映射表（EXE 同级）===
if not exist "dist\脱敏工具\config" mkdir "dist\脱敏工具\config"
if exist "config\rules.json" (
  copy /y "config\rules.json" "dist\脱敏工具\config\rules.json" >nul
  echo 已复制映射表到 dist\脱敏工具\config\rules.json
) else (
  echo [提示] 未找到 config\rules.json，请手动放入 dist\脱敏工具\config\
)

echo === 4. 完成 ===
echo 产物目录: dist\脱敏工具\
echo 脱敏日志自动保存在 EXE 同级的 logs\ 目录（年月日_时分秒.csv，每次一个）
echo 若要对外分发，先把产物里的 config\ 目录删掉（内含真实公司名）
pause