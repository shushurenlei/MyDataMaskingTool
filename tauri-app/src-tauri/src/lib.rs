pub mod batch;
pub mod diag;
pub mod engine;
pub mod logger;
pub mod mapping;
pub mod ner;
pub mod processors;
pub mod reversible;

use chrono::Local;
use engine::Engine;
use logger::Logger;
use mapping::{load_config, rules_for_level, save_config as save_cfg_file, Tables};
use ner::NameMasker;
use processors::xlsx::inspect_xlsx_headers;
use reversible::{build_restore_engine, load_key_file, save_key_file, SensitiveMasker};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;

pub const VERSION: &str = "v3.0 (Rust)";

#[derive(Default)]
pub struct AppState {
    pub tables: Mutex<Tables>,
    pub pan_alias_code: Mutex<HashMap<String, String>>,
    pub last_logger: Mutex<Option<Logger>>,
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_dir() -> PathBuf {
    exe_dir().join("config")
}

fn logs_dir() -> PathBuf {
    exe_dir().join("logs")
}

fn last_config_file() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".desensitize").join("last.json"))
}

fn load_last_rules_path() -> Option<String> {
    let p = last_config_file()?;
    let raw = fs::read_to_string(p).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get("rules_path")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn save_last_rules_path(path: &str) {
    if let Some(p) = last_config_file() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(
            p,
            serde_json::json!({ "rules_path": path }).to_string(),
        );
    }
}

fn save_log_csv(logger: &Logger, stamp: &str) -> String {
    if logger.records.is_empty() {
        return String::new();
    }
    let dir = logs_dir();
    if fs::create_dir_all(&dir).is_err() {
        return String::new();
    }
    let mut path = dir.join(format!("{}.csv", stamp));
    let mut seq = 1usize;
    while path.exists() {
        path = dir.join(format!("{}_{}.csv", stamp, seq));
        seq += 1;
    }
    if logger.export_csv(&path).is_ok() {
        path.to_string_lossy().into_owned()
    } else {
        String::new()
    }
}

#[tauri::command]
fn get_version() -> String {
    VERSION.to_string()
}

#[tauri::command]
fn report_ready(detail: String) -> bool {
    diag::step("前端界面初始化完成", true, &detail);
    true
}

#[tauri::command]
fn get_default_rules_path() -> String {
    if let Some(last) = load_last_rules_path() {
        if Path::new(&last).exists() {
            return last;
        }
    }
    config_dir().join("rules.json").to_string_lossy().into_owned()
}

#[tauri::command]
fn load_rules(path: String, state: State<'_, AppState>) -> serde_json::Value {
    let p = PathBuf::from(&path);
    if path.is_empty() || !p.exists() {
        return serde_json::json!({
            "error": format!("映射配置文件不存在: {}", path),
            "hint": format!("未找到映射配置。可点「更换文件」加载 rules.json，或展开编辑后保存。")
        });
    }
    match load_config(&p) {
        Ok(cfg) => {
            let counts = serde_json::json!({
                "rows": cfg.tables.rows.len(),
                "banks": cfg.tables.banks.len(),
                "others": cfg.tables.others.len(),
            });
            let tables_val = serde_json::to_value(&cfg.tables).unwrap_or_default();
            *state.tables.lock().unwrap() = cfg.tables;
            *state.pan_alias_code.lock().unwrap() = cfg.pan_alias_code;
            save_last_rules_path(&path);
            serde_json::json!({
                "tables": tables_val,
                "counts": counts,
                "loaded_from": path,
                "from_builtin": false,
                "save_path": path,
            })
        }
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
fn save_config(path: String, tables_json: String, state: State<'_, AppState>) -> serde_json::Value {
    let tables: Tables = match serde_json::from_str(&tables_json) {
        Ok(t) => t,
        Err(e) => return serde_json::json!({ "error": format!("数据格式错误: {}", e) }),
    };
    let pan = state.pan_alias_code.lock().unwrap().clone();
    match save_cfg_file(Path::new(&path), &tables, &pan) {
        Ok(()) => {
            *state.tables.lock().unwrap() = tables;
            save_last_rules_path(&path);
            serde_json::json!({ "ok": true })
        }
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
async fn pick_open_json(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("JSON", &["json"])
            .blocking_pick_file()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_open_doc(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("Documents", &["docx", "xlsx", "pdf", "txt"])
            .blocking_pick_file()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_dir(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .blocking_pick_folder()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_save_csv(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name("处理日志.csv")
            .add_filter("CSV", &["csv"])
            .blocking_save_file()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
fn inspect_xlsx_columns(path: String) -> serde_json::Value {
    let p = Path::new(&path);
    if !p.is_file() || !path.to_lowercase().ends_with(".xlsx") {
        return serde_json::json!({ "headers": [] });
    }
    match inspect_xlsx_headers(p) {
        Ok(headers) => serde_json::json!({ "headers": headers }),
        Err(e) => serde_json::json!({ "headers": [], "error": e }),
    }
}

#[derive(Debug, Deserialize, Default)]
struct DesensitizeOptions {
    #[serde(default = "default_level")]
    level: u8,
    #[serde(default = "default_true")]
    enable_ner: bool,
    #[serde(default)]
    whitelist: Vec<String>,
    builtins: Option<Vec<String>>,
    #[serde(default)]
    custom_fields: Vec<String>,
    #[serde(default)]
    column_rules: HashMap<String, String>,
}

fn default_level() -> u8 {
    2
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize)]
struct ProgressPayload {
    done: usize,
    total: usize,
    rec: logger::LogRecord,
}

#[tauri::command]
fn start_desensitize(
    app: AppHandle,
    input_path: String,
    output_dir: String,
    options: Option<DesensitizeOptions>,
    state: State<'_, AppState>,
) -> serde_json::Value {
    let opts = options.unwrap_or_default();
    let tables = state.tables.lock().unwrap().clone();
    let pan = state.pan_alias_code.lock().unwrap().clone();

    let level = opts.level;
    let rules = rules_for_level(&tables, &pan, level);
    let sensitive_masker = if level == 1 {
        Some(SensitiveMasker::new(opts.builtins, opts.custom_fields))
    } else {
        None
    };
    let name_masker = if (level == 1 || level == 2) && opts.enable_ner {
        Some(NameMasker::new(opts.whitelist))
    } else {
        None
    };

    let mut engine = Engine::new(rules, sensitive_masker, name_masker);
    if level == 1 {
        engine.column_rules = opts.column_rules;
    }

    let stamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let app_clone = app.clone();

    std::thread::spawn(move || {
        let mut logger = Logger::default();
        let res = batch::process_batch(
            Path::new(&input_path),
            Path::new(&output_dir),
            &engine,
            &mut logger,
            |done, total, rec| {
                let _ = app_clone.emit(
                    "mask-progress",
                    ProgressPayload {
                        done,
                        total,
                        rec: rec.clone(),
                    },
                );
            },
        );

        let log_path = save_log_csv(&logger, &stamp);
        let mut summary = serde_json::to_value(logger.summary()).unwrap_or_default();
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("log_path".to_string(), serde_json::Value::String(log_path));
            if level == 1 {
                let key_map = engine.export_key_map();
                if !key_map.is_empty() {
                    let kp = Path::new(&output_dir).join(format!("还原钥匙_{}.json", stamp));
                    if save_key_file(&kp, &key_map, &input_path).is_ok() {
                        obj.insert(
                            "key_path".to_string(),
                            serde_json::Value::String(kp.to_string_lossy().into_owned()),
                        );
                    }
                }
            }
            if let Err(ref e) = res {
                obj.insert("error".to_string(), serde_json::Value::String(e.clone()));
            }
        }

        if let Some(st) = app_clone.try_state::<AppState>() {
            *st.last_logger.lock().unwrap() = Some(logger);
        }

        let ev = if res.is_err() { "mask-fail" } else { "mask-done" };
        let _ = app_clone.emit(ev, summary);
    });

    serde_json::json!({ "started": true })
}

#[tauri::command]
fn restore_text(key_path: String, text: String) -> serde_json::Value {
    let p = Path::new(&key_path);
    if !p.exists() {
        return serde_json::json!({ "error": "请先选择有效的还原钥匙文件" });
    }
    match load_key_file(p) {
        Ok(km) => {
            let eng = build_restore_engine(&km);
            let hits = eng.hit_count(&text);
            let restored = eng.apply(&text);
            serde_json::json!({ "text": restored, "hits": hits })
        }
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
fn start_restore(
    app: AppHandle,
    key_path: String,
    input_path: String,
    output_dir: String,
) -> serde_json::Value {
    let p = Path::new(&key_path);
    if !p.exists() {
        return serde_json::json!({ "error": "请先选择有效的还原钥匙文件" });
    }
    let key_map = match load_key_file(p) {
        Ok(km) => km,
        Err(e) => return serde_json::json!({ "error": e }),
    };
    let engine = build_restore_engine(&key_map);
    let stamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let app_clone = app.clone();

    std::thread::spawn(move || {
        let mut logger = Logger::default();
        let res = batch::process_batch(
            Path::new(&input_path),
            Path::new(&output_dir),
            &engine,
            &mut logger,
            |done, total, rec| {
                let _ = app_clone.emit(
                    "restore-progress",
                    ProgressPayload {
                        done,
                        total,
                        rec: rec.clone(),
                    },
                );
            },
        );
        let log_path = save_log_csv(&logger, &stamp);
        let mut summary = serde_json::to_value(logger.summary()).unwrap_or_default();
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("log_path".to_string(), serde_json::Value::String(log_path));
            if let Err(ref e) = res {
                obj.insert("error".to_string(), serde_json::Value::String(e.clone()));
            }
        }
        let ev = if res.is_err() {
            "restore-fail"
        } else {
            "restore-done"
        };
        let _ = app_clone.emit(ev, summary);
    });

    serde_json::json!({ "started": true })
}

#[tauri::command]
fn open_dir(path: String) -> String {
    if path.is_empty() {
        return String::new();
    }
    let _ = fs::create_dir_all(&path);
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(&path).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(&path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(&path).spawn();
    path
}

#[tauri::command]
fn open_logs_dir() -> String {
    open_dir(logs_dir().to_string_lossy().into_owned())
}

#[tauri::command]
fn export_logs(path: String, state: State<'_, AppState>) -> bool {
    let guard = state.last_logger.lock().unwrap();
    if let Some(ref logger) = *guard {
        if !logger.records.is_empty() {
            return logger.export_csv(Path::new(&path)).is_ok();
        }
    }
    false
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn probe_writable_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建目录失败: {}", e))?;
    let probe = dir.join(".wv2_write_probe.tmp");
    fs::File::create(&probe).map_err(|e| format!("写入测试失败: {}", e))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn webview_data_candidates(app: &tauri::App) -> Vec<PathBuf> {
    let mut list = Vec::new();
    list.push(exe_dir().join("webview_data"));
    list.push(std::env::temp_dir().join("desensitize-tool-webview"));
    if let Ok(local_dir) = app.path().app_local_data_dir() {
        list.push(local_dir);
    }
    list
}

fn create_main_window(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let win_cfg = app
        .config()
        .app
        .windows
        .first()
        .cloned()
        .ok_or("tauri.conf.json 中缺少窗口配置")?;

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let mut last_err: Option<String> = None;
        for dir in webview_data_candidates(app) {
            match probe_writable_dir(&dir) {
                Ok(()) => {
                    diag::step(
                        "选择 WebView2 数据目录",
                        true,
                        &dir.display().to_string(),
                    );
                }
                Err(e) => {
                    diag::step(
                        "跳过不可写的 WebView2 候选目录",
                        false,
                        &format!("{} ({})", dir.display(), e),
                    );
                    last_err = Some(format!("{}: {}", dir.display(), e));
                    continue;
                }
            }

            if app.get_webview_window(&win_cfg.label).is_some() {
                return Ok(());
            }

            match WebviewWindowBuilder::from_config(app.handle(), &win_cfg)
                .and_then(|b| b.data_directory(dir.clone()).build())
            {
                Ok(_) => {
                    diag::step(
                        "创建 WebView2 主窗口成功",
                        true,
                        &format!("数据目录 = {}", dir.display()),
                    );
                    return Ok(());
                }
                Err(e) => {
                    let msg = format!("{} -> {}", dir.display(), e);
                    diag::step("该目录创建 WebView2 窗口失败，尝试下一个候选", false, &msg);
                    last_err = Some(msg);
                }
            }
        }
        return Err(last_err
            .unwrap_or_else(|| "所有 WebView2 数据目录候选均不可用".to_string())
            .into());
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        WebviewWindowBuilder::from_config(app.handle(), &win_cfg)?.build()?;
        diag::step("创建主窗口成功", true, "");
        Ok(())
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    diag::init(VERSION);
    diag::install_panic_hook();

    match fs::create_dir_all(config_dir()) {
        Ok(_) => diag::step("确保 config 目录存在", true, ""),
        Err(e) => diag::step("确保 config 目录存在", false, &e.to_string()),
    }
    match fs::create_dir_all(logs_dir()) {
        Ok(_) => diag::step("确保 logs 目录存在", true, ""),
        Err(e) => diag::step("确保 logs 目录存在", false, &e.to_string()),
    }

    diag::step("准备初始化 Tauri 与 WebView 窗口", true, "");

    let res = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            diag::step("进入 Tauri setup 回调", true, "");
            create_main_window(app)?;
            let win_names: Vec<String> = app.webview_windows().keys().cloned().collect();
            diag::step(
                "Tauri setup 回调完成",
                true,
                &format!("窗口列表: {:?}", win_names),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_version,
            report_ready,
            get_default_rules_path,
            load_rules,
            save_config,
            pick_open_json,
            pick_open_doc,
            pick_dir,
            pick_save_csv,
            inspect_xlsx_columns,
            start_desensitize,
            restore_text,
            start_restore,
            open_dir,
            open_logs_dir,
            export_logs,
        ])
        .run(tauri::generate_context!());

    match res {
        Ok(_) => {
            diag::step("程序正常退出", true, "");
        }
        Err(e) => {
            let msg = format!("{:?}", e);
            diag::step("Tauri 启动或运行失败", false, &msg);
            let lp = diag::log_path_string();
            diag::show_error_dialog(
                "脱敏工具 - 启动失败",
                &format!(
                    "程序启动失败：\n{}\n\n诊断日志已保存到：\n{}\n\n请将该日志文件发给技术支持排查。\n（若为 Windows 10，请确认已安装 Microsoft Edge WebView2 Runtime）",
                    msg, lp
                ),
            );
        }
    }
}
