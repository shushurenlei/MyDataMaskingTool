//! 启动诊断日志模块。
//!
//! Windows 发行版使用 `windows_subsystem = "windows"`（无控制台窗口），
//! 一旦启动失败用户只能看到「双击没反应、任务管理器里也没有」。
//! 本模块在程序进入 `main()` 的第一时间创建 `启动诊断.txt`，每步实时刷盘，
//! 并在发生 panic 或 Tauri 启动错误时弹出系统原生提示框，方便远程排查。

use chrono::Local;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const FILENAME: &str = "启动诊断.txt";

static LOG_FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static LOG_PATH: OnceLock<String> = OnceLock::new();

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn dir_state(path: &Path) -> String {
    if !path.exists() {
        return "不存在".to_string();
    }
    if !path.is_dir() {
        return "存在但不是目录".to_string();
    }
    let probe = path.join(".write_probe.tmp");
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            "正常（可写）".to_string()
        }
        Err(e) => format!("存在但不可写（{}）", e),
    }
}

#[cfg(target_os = "windows")]
fn check_webview2() -> String {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for env_key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(env_key) {
            candidates.push(
                PathBuf::from(base)
                    .join("Microsoft")
                    .join("EdgeWebView")
                    .join("Application"),
            );
        }
    }
    let mut found: Vec<String> = Vec::new();
    for base in candidates {
        if let Ok(entries) = fs::read_dir(&base) {
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                if name.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                    found.push(format!("{} ({})", name, base.display()));
                }
            }
        }
    }
    if found.is_empty() {
        "未在常见目录检测到（若为 Win10 / LTSC / 精简版，可能缺失 WebView2 Runtime）".to_string()
    } else {
        found.join("; ")
    }
}

#[cfg(not(target_os = "windows"))]
fn check_webview2() -> String {
    "非 Windows 系统，跳过".to_string()
}

#[cfg(target_os = "windows")]
fn check_vcruntime() -> String {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let dll = PathBuf::from(&sys_root)
        .join("System32")
        .join("vcruntime140.dll");
    if dll.exists() {
        format!("已找到 ({})", dll.display())
    } else {
        format!("未找到 ({})", dll.display())
    }
}

#[cfg(not(target_os = "windows"))]
fn check_vcruntime() -> String {
    "非 Windows 系统，跳过".to_string()
}

fn open_log_file() -> (PathBuf, Option<File>, Option<String>) {
    let primary = exe_dir().join(FILENAME);
    match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&primary)
    {
        Ok(f) => (primary, Some(f), None),
        Err(primary_err) => {
            let fallback = std::env::temp_dir().join(format!("脱敏工具_{}", FILENAME));
            match OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&fallback)
            {
                Ok(f) => (
                    fallback,
                    Some(f),
                    Some(format!(
                        "程序目录不可写（{}），日志已改存到临时目录",
                        primary_err
                    )),
                ),
                Err(_) => (primary, None, Some(format!("日志创建失败: {}", primary_err))),
            }
        }
    }
}

fn write_raw(line: &str) {
    if let Some(lock) = LOG_FILE.get() {
        if let Ok(mut guard) = lock.lock() {
            if let Some(ref mut f) = *guard {
                let _ = writeln!(f, "{}", line);
                let _ = f.flush();
            }
        }
    }
}

/// 初始化启动诊断日志（应作为 `run()` 的第一行调用）。
pub fn init(version: &str) {
    let (path, file, fallback_note) = open_log_file();
    let _ = LOG_PATH.set(path.to_string_lossy().into_owned());
    let _ = LOG_FILE.set(Mutex::new(file));

    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("(获取失败: {})", e));
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("(获取失败: {})", e));
    let ed = exe_dir();

    write_raw("========================================================");
    write_raw("离线批量脱敏工具 · 启动诊断日志");
    write_raw("========================================================");
    write_raw(&format!("时间       : {}", now));
    write_raw(&format!("版本       : {}", version));
    write_raw(&format!(
        "系统 / 架构 : {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    write_raw(&format!("可执行文件 : {}", exe_path));
    write_raw(&format!("当前工作目录: {}", cwd));
    write_raw(&format!("诊断日志路径: {}", path.display()));
    if let Some(note) = fallback_note {
        write_raw(&format!("目录提示   : {}", note));
    }

    write_raw("");
    write_raw("--- 环境检查 ---");
    write_raw(&format!("程序目录   : {}", dir_state(&ed)));
    write_raw(&format!("config 目录: {}", dir_state(&ed.join("config"))));
    write_raw(&format!("logs 目录  : {}", dir_state(&ed.join("logs"))));
    write_raw(&format!("WebView2   : {}", check_webview2()));
    write_raw(&format!("VC++ 运行库: {}", check_vcruntime()));
    if let Ok(v) = std::env::var("PROCESSOR_ARCHITECTURE") {
        write_raw(&format!("PROC_ARCH  : {}", v));
    }
    if let Ok(v) = std::env::var("PROCESSOR_ARCHITEW6432") {
        write_raw(&format!("ARCHITEW64 : {}", v));
    }
    if let Ok(v) = std::env::var("LOCALAPPDATA") {
        write_raw(&format!("LOCALAPPDATA: {}", v));
    }
    if let Ok(v) = std::env::var("TEMP") {
        write_raw(&format!("TEMP       : {}", v));
    }

    write_raw("");
    write_raw("--- 启动步骤 ---");
    step("进入程序主入口", true, "");
}

/// 记录一个启动步骤并立即刷盘。
pub fn step(name: &str, ok: bool, detail: &str) {
    let ts = Local::now().format("%H:%M:%S%.3f");
    let tag = if ok { "OK" } else { "失败" };
    if detail.is_empty() {
        write_raw(&format!("[{}] [{}] {}", ts, tag, name));
    } else {
        write_raw(&format!("[{}] [{}] {} -- {}", ts, tag, name, detail));
    }
}

/// 返回诊断日志文件的路径字符串。
pub fn log_path_string() -> String {
    LOG_PATH
        .get()
        .cloned()
        .unwrap_or_else(|| exe_dir().join(FILENAME).to_string_lossy().into_owned())
}

/// 安装全局 panic 钩子：写入日志并在 Windows 下弹窗提示。
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "未知 panic 原因".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "未知位置".to_string());
        let detail = format!("{} @ {}", payload, loc);
        step("程序发生未捕获异常 (panic)", false, &detail);
        let bt = std::backtrace::Backtrace::force_capture();
        write_raw("--- Backtrace ---");
        write_raw(&format!("{}", bt));

        let lp = log_path_string();
        show_error_dialog(
            "脱敏工具 - 启动异常",
            &format!(
                "程序发生异常而退出：\n{}\n\n诊断日志已保存到：\n{}\n\n请将该日志文件发给技术支持排查。",
                detail, lp
            ),
        );
        prev(info);
    }));
}

/// 弹出系统原生错误提示框（Windows 使用 MessageBoxW；非 Windows 输出到 stderr）。
#[cfg(target_os = "windows")]
pub fn show_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            utype: u32,
        ) -> i32;
    }

    let to_wide = |s: &str| -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    };
    let text_w = to_wide(message);
    let title_w = to_wide(title);
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_error_dialog(title: &str, message: &str) {
    eprintln!("[{}] {}", title, message);
}
