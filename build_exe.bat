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
  --collect-all pythonnet ^
  --collect-all clr_loader ^
  --collect-data jieba ^
  --hidden-import clr ^
  main.py
if errorlevel 1 (echo 打包失败 & pause & exit /b 1)

echo === 3. 生成运行目录（EXE 同级）===
REM config 给用户放映射表、logs 存脱敏日志。这两个目录必须落在 EXE 同级，
REM 而 PyInstaller 的 --add-data 只能放进 _internal\，所以在这里手动建。
REM 目录里留占位文件：空目录可能不被压缩/artifact 保留。
REM 映射表刻意不随包分发（含真实公司名），只放一份格式示例。
if not exist "dist\脱敏工具\config" mkdir "dist\脱敏工具\config"
if exist "config\rules.example.json" copy /y "config\rules.example.json" "dist\脱敏工具\config\rules.example.json" >nul
if exist "config\说明.txt" copy /y "config\说明.txt" "dist\脱敏工具\config\说明.txt" >nul
if not exist "dist\脱敏工具\logs" mkdir "dist\脱敏工具\logs"
if not exist "dist\脱敏工具\logs\.keep" type nul > "dist\脱敏工具\logs\.keep"

echo === 4. 完成 ===
for /f "delims=" %%v in ('python -c "import sys;sys.path.insert(0,'src');from desensitize.version import VERSION;print(VERSION)"') do set VER=%%v
echo 产物目录: dist\脱敏工具\   (版本 %VER%)
echo   把 rules.json 放进 dist\脱敏工具\config\ 即可使用（无需先运行程序）
echo   脱敏日志会自动写到 dist\脱敏工具\logs\（年月日_时分秒.csv）
echo 若要对外分发，先把 config\rules.json 删掉
pause