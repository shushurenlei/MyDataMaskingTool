@echo off
chcp 65001 >nul
setlocal EnableDelayedExpansion

set "APP_DIR=%~dp0"
set "EXE=%APP_DIR%MyDataMaskingTool.exe"
set "LOG=%APP_DIR%启动诊断_环境.txt"

echo 正在采集系统环境并尝试启动脱敏工具，请稍候...
(
  echo ========================================================
  echo 离线批量脱敏工具 · Windows 环境与启动诊断
  echo ========================================================
  echo 时间     : %date% %time%
  echo 脚本目录 : %APP_DIR%
  echo 架构     : PROCESSOR_ARCHITECTURE=%PROCESSOR_ARCHITECTURE% / ARCHITEW6432=%PROCESSOR_ARCHITEW6432%
  echo 用户名   : %USERNAME%
  echo LOCALAPPDATA: %LOCALAPPDATA%
  echo TEMP     : %TEMP%
  echo.
  echo --- Windows 版本 ---
  ver
  echo.
  echo --- 可执行文件检查 ---
  if exist "%EXE%" (
    for %%F in ("%EXE%") do echo 已找到: %%~fF ^(大小: %%~zF 字节^)
  ) else (
    echo [错误] 未找到 %EXE%
  )
  echo.
  echo --- VC++ 运行库检查 ---
  for %%D in (vcruntime140.dll vcruntime140_1.dll msvcp140.dll) do (
    if exist "%SystemRoot%\System32\%%D" (
      echo [已找到] %SystemRoot%\System32\%%D
    ) else (
      echo [缺失]   %SystemRoot%\System32\%%D
    )
  )
  echo.
  echo --- WebView2 目录检查 ---
  if exist "%ProgramFiles(x86)%\Microsoft\EdgeWebView\Application" (
    echo [存在] %ProgramFiles(x86)%\Microsoft\EdgeWebView\Application
    dir /b "%ProgramFiles(x86)%\Microsoft\EdgeWebView\Application" 2>nul
  ) else (
    echo [不存在] %ProgramFiles(x86)%\Microsoft\EdgeWebView\Application
  )
  if exist "%ProgramFiles%\Microsoft\EdgeWebView\Application" (
    echo [存在] %ProgramFiles%\Microsoft\EdgeWebView\Application
    dir /b "%ProgramFiles%\Microsoft\EdgeWebView\Application" 2>nul
  ) else (
    echo [不存在] %ProgramFiles%\Microsoft\EdgeWebView\Application
  )
  if exist "%LOCALAPPDATA%\Microsoft\EdgeWebView\Application" (
    echo [存在] %LOCALAPPDATA%\Microsoft\EdgeWebView\Application
    dir /b "%LOCALAPPDATA%\Microsoft\EdgeWebView\Application" 2>nul
  ) else (
    echo [不存在] %LOCALAPPDATA%\Microsoft\EdgeWebView\Application
  )
  echo.
  echo --- WebView2 注册表检查 ---
  reg query "HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" /v pv 2>&1
  reg query "HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" /v pv 2>&1
  echo.
  echo --- 启动 MyDataMaskingTool.exe ---
) > "%LOG%" 2>&1

if not exist "%EXE%" (
  echo 未找到 MyDataMaskingTool.exe，请确认与诊断脚本在同一目录！
  pause
  exit /b 1
)

start "" /wait "%EXE%"
set "RC=%ERRORLEVEL%"

(
  echo 进程退出码 (ERRORLEVEL): !RC!
  echo.
  echo --- 程序内部诊断日志检查 ---
  if exist "%APP_DIR%启动诊断.txt" (
    echo [已生成] %APP_DIR%启动诊断.txt
  ) else if exist "%TEMP%\脱敏工具_启动诊断.txt" (
    echo [已生成到临时目录] %TEMP%\脱敏工具_启动诊断.txt
  ) else (
    echo [未生成] 程序未能进入主入口（常见原因：缺少 DLL、32位系统、或被杀毒软件拦截）
  )
) >> "%LOG%" 2>&1

echo.
echo ========================================================
echo 诊断完成，进程退出码: !RC!
echo 请将以下文件发给技术支持：
echo   1. %LOG%
if exist "%APP_DIR%启动诊断.txt" (
  echo   2. %APP_DIR%启动诊断.txt
) else if exist "%TEMP%\脱敏工具_启动诊断.txt" (
  echo   2. %TEMP%\脱敏工具_启动诊断.txt
)
echo ========================================================
pause
