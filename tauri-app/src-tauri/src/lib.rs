pub mod batch;
pub mod diag;
pub mod engine;
pub mod logger;
pub mod mapping;
pub mod mapping_io;
pub mod ner;
pub mod processors;
pub mod reversible;
pub mod rules;

use chrono::Local;
use engine::Engine;
use logger::Logger;
use mapping::{load_config, rules_for_level, save_config as save_cfg_file, Tables};
use ner::NameMasker;
use processors::xlsx::inspect_xlsx_headers;
use reversible::{build_restore_engine, load_key_file, save_key_file, SensitiveMasker};
use rules::{
    builtin_patterns, load_patterns, load_patterns_strict, save_patterns as save_patterns_file,
    PatternConfig,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_updater::{Update, UpdaterExt};

pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"), " (Rust)");

#[derive(Default)]
pub struct AppState {
    pub tables: Mutex<Tables>,
    pub pan_alias_code: Mutex<HashMap<String, String>>,
    pub last_logger: Mutex<Option<Logger>>,
    pub patterns: Mutex<PatternConfig>,
    pub patterns_path: Mutex<String>,
    /// 启动时读取到的本机映射表路径（不依赖 ~/.desensitize 的跨会话记忆）。
    pub initial_rules_path: Mutex<String>,
    /// 已检查到但尚未安装的更新。
    pub pending_update: Mutex<Option<Update>>,
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".desensitize_write_probe.tmp");
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 程序数据根目录：
/// - 便携模式（exe 同级已有 config 目录，兼容旧版目录）→ exe 同级目录；
/// - 安装版默认模式 → 系统用户数据目录（与程序安装目录隔离，升级/自动更新不丢配置）；
/// - 若用户数据目录不可写（部分受限内网环境），再回退到 exe 同级目录。
fn app_data_root() -> PathBuf {
    let exe = exe_dir();
    if exe.join("config").exists() {
        return exe;
    }
    if let Some(data_dir) = dirs::data_dir().map(|d| d.join("desensitize-tool")) {
        if dir_writable(&data_dir) {
            return data_dir;
        }
    }
    exe
}

fn config_dir() -> PathBuf {
    app_data_root().join("config")
}

fn logs_dir() -> PathBuf {
    app_data_root().join("logs")
}

fn default_patterns_path() -> PathBuf {
    config_dir().join("patterns.json")
}

fn last_config_file() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".desensitize").join("last.json"))
}

fn load_last_field(key: &str) -> Option<String> {
    let p = last_config_file()?;
    let raw = fs::read_to_string(p).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn save_last_field(key: &str, value: &str) {
    if let Some(p) = last_config_file() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut obj = fs::read_to_string(&p)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if value.is_empty() {
            obj.remove(key);
        } else {
            obj.insert(key.to_string(), serde_json::Value::String(value.to_string()));
        }
        let _ = fs::write(p, serde_json::Value::Object(obj).to_string());
    }
}

fn load_last_rules_path() -> Option<String> {
    load_last_field("rules_path")
}

fn save_last_rules_path(path: &str) {
    save_last_field("rules_path", path);
}

fn load_last_patterns_path() -> Option<String> {
    load_last_field("patterns_path")
}

fn save_last_patterns_path(path: &str) {
    save_last_field("patterns_path", path);
}

fn dir_of_path(p: &str) -> Option<String> {
    let path = Path::new(p);
    if path.is_dir() {
        Some(p.to_string())
    } else {
        path.parent()
            .filter(|par| !par.as_os_str().is_empty())
            .map(|par| par.to_string_lossy().into_owned())
    }
}

fn apply_last_dir<R: tauri::Runtime>(
    builder: tauri_plugin_dialog::FileDialogBuilder<R>,
    key: &str,
) -> tauri_plugin_dialog::FileDialogBuilder<R> {
    if let Some(d) = load_last_field(key) {
        if Path::new(&d).is_dir() {
            return builder.set_directory(d);
        }
    }
    builder
}

fn remember_dir_for_path(key: &str, picked: &str) {
    if !picked.is_empty() {
        if let Some(dir) = dir_of_path(picked) {
            save_last_field(key, &dir);
        }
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
fn get_default_rules_path(state: State<'_, AppState>) -> String {
    let initial = state.initial_rules_path.lock().unwrap().clone();
    if !initial.is_empty() {
        return initial;
    }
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
        // 不再内置公司映射表：未导入时返回空表，用户可自行录入或导入映射文件
        let empty = Tables::default();
        let counts = serde_json::json!({ "rows": 0, "banks": 0, "others": 0 });
        let tables_val = serde_json::to_value(&empty).unwrap_or_default();
        *state.tables.lock().unwrap() = empty;
        *state.pan_alias_code.lock().unwrap() = HashMap::new();
        return serde_json::json!({
            "tables": tables_val,
            "counts": counts,
            "loaded_from": "",
            "missing": true,
            "save_path": path,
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
fn get_patterns(state: State<'_, AppState>) -> serde_json::Value {
    let default_path = default_patterns_path();
    let path_str = state.patterns_path.lock().unwrap().clone();
    let active_path = if path_str.is_empty() {
        default_path.clone()
    } else {
        PathBuf::from(&path_str)
    };
    let exists = active_path.is_file();
    let current = if exists {
        load_patterns(Some(&active_path))
    } else {
        load_patterns(Some(&default_path))
    };
    *state.patterns.lock().unwrap() = current.clone();
    let effective_path = if exists { active_path } else { default_path.clone() };
    let effective_exists = effective_path.is_file();
    serde_json::json!({
        "config": current,
        "path": effective_path.to_string_lossy().into_owned(),
        "builtin": !effective_exists,
        "is_external": effective_exists && effective_path != default_path,
    })
}

#[tauri::command]
fn reset_builtin_patterns(state: State<'_, AppState>) -> serde_json::Value {
    let default_path = default_patterns_path();
    let cfg = builtin_patterns();
    *state.patterns.lock().unwrap() = cfg.clone();
    *state.patterns_path.lock().unwrap() = default_path.to_string_lossy().into_owned();
    save_last_patterns_path("");
    serde_json::json!({
        "config": cfg,
        "path": default_path.to_string_lossy().into_owned(),
        "builtin": true,
        "is_external": false,
    })
}

#[tauri::command]
fn save_patterns(path: String, config_json: String, state: State<'_, AppState>) -> serde_json::Value {
    let cfg: PatternConfig = match serde_json::from_str(&config_json) {
        Ok(c) => c,
        Err(e) => return serde_json::json!({ "error": format!("规则配置格式错误: {}", e) }),
    };
    let target = if path.trim().is_empty() {
        default_patterns_path()
    } else {
        PathBuf::from(&path)
    };
    match save_patterns_file(&target, &cfg) {
        Ok(()) => {
            let target_str = target.to_string_lossy().into_owned();
            *state.patterns.lock().unwrap() = cfg;
            *state.patterns_path.lock().unwrap() = target_str.clone();
            save_last_patterns_path(&target_str);
            serde_json::json!({ "ok": true, "path": target_str })
        }
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
fn load_patterns_file(path: String, state: State<'_, AppState>) -> serde_json::Value {
    let p = PathBuf::from(&path);
    match load_patterns_strict(&p) {
        Ok(cfg) => {
            *state.patterns.lock().unwrap() = cfg.clone();
            *state.patterns_path.lock().unwrap() = path.clone();
            save_last_patterns_path(&path);
            serde_json::json!({
                "config": cfg,
                "path": path,
                "builtin": false,
                "is_external": p != default_patterns_path(),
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
async fn pick_open_json(app: AppHandle, purpose: Option<String>) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = match purpose.as_deref() {
            Some("restore_key") => "last_key_dir",
            Some("patterns") => "last_patterns_dir",
            _ => "last_mapping_dir",
        };
        let picked = apply_last_dir(app.dialog().file().add_filter("JSON", &["json"]), key)
            .blocking_pick_file()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        remember_dir_for_path(key, &picked);
        picked
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_open_mapping(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = "last_mapping_dir";
        let picked = apply_last_dir(
            app.dialog()
                .file()
                .add_filter("映射文件 (xlsx/csv/json)", &["xlsx", "csv", "json"]),
            key,
        )
        .blocking_pick_file()
        .and_then(|fp| fp.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
        remember_dir_for_path(key, &picked);
        picked
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_save_xlsx(app: AppHandle, default_name: String) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = "last_mapping_dir";
        let mut path = apply_last_dir(
            app.dialog()
                .file()
                .add_filter("Excel 工作簿", &["xlsx"])
                .set_file_name(&default_name),
            key,
        )
        .blocking_save_file()
        .and_then(|fp| fp.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
        if !path.is_empty() && !path.to_lowercase().ends_with(".xlsx") {
            path.push_str(".xlsx");
        }
        remember_dir_for_path(key, &path);
        path
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_save_json(app: AppHandle, default_name: String) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = "last_mapping_dir";
        let mut path = apply_last_dir(
            app.dialog()
                .file()
                .add_filter("JSON", &["json"])
                .set_file_name(&default_name),
            key,
        )
        .blocking_save_file()
        .and_then(|fp| fp.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
        if !path.is_empty() && !path.to_lowercase().ends_with(".json") {
            path.push_str(".json");
        }
        remember_dir_for_path(key, &path);
        path
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
fn export_mapping_template(path: String) -> serde_json::Value {
    if path.trim().is_empty() {
        return serde_json::json!({ "error": "保存路径不能为空" });
    }
    match mapping_io::export_mapping_template_xlsx(Path::new(&path)) {
        Ok(()) => serde_json::json!({ "ok": true, "path": path }),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
fn export_mapping_file(
    path: String,
    tables_json: String,
    state: State<'_, AppState>,
) -> serde_json::Value {
    if path.trim().is_empty() {
        return serde_json::json!({ "error": "导出路径不能为空" });
    }
    let tables: Tables = match serde_json::from_str(&tables_json) {
        Ok(t) => t,
        Err(e) => return serde_json::json!({ "error": format!("数据格式错误: {}", e) }),
    };
    let res = if path.to_lowercase().ends_with(".xlsx") {
        mapping_io::export_mapping_xlsx(Path::new(&path), &tables)
    } else {
        let pan = state.pan_alias_code.lock().unwrap().clone();
        save_cfg_file(Path::new(&path), &tables, &pan)
    };
    match res {
        Ok(()) => serde_json::json!({ "ok": true, "path": path }),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
fn preview_mapping_import(
    path: String,
    mode: String,
    auto_gen_code: Option<bool>,
    prefixes: Option<HashMap<String, String>>,
    state: State<'_, AppState>,
) -> serde_json::Value {
    let current = state.tables.lock().unwrap().clone();
    let opts = mapping_io::ImportOptions {
        auto_gen_code: auto_gen_code.unwrap_or(false),
        prefixes: prefixes.unwrap_or_default(),
    };
    let existing_ref = if mode == "append" {
        Some(&current)
    } else {
        None
    };
    let outcome = match mapping_io::import_mapping_file_with_options(
        Path::new(&path),
        &opts,
        existing_ref,
    ) {
        Ok(o) => o,
        Err(e) => return serde_json::json!({ "error": e }),
    };
    let conflicts = mapping_io::detect_conflicts(&current, &outcome.tables, &mode);
    let existing_total = current.rows.len() + current.banks.len() + current.others.len();
    serde_json::json!({
        "source_kind": outcome.source_kind,
        "counts": {
            "rows": outcome.tables.rows.len(),
            "banks": outcome.tables.banks.len(),
            "others": outcome.tables.others.len(),
        },
        "existing_total": existing_total,
        "missing_code_count": outcome.missing_code_count,
        "generated_count": outcome.generated_count,
        "generated_samples": outcome.generated_samples,
        "conflicts": conflicts,
        "warnings": outcome.warnings,
    })
}

#[tauri::command]
fn import_mapping_file(
    path: String,
    mode: String,
    save_path: String,
    auto_gen_code: Option<bool>,
    conflict_policy: Option<String>,
    prefixes: Option<HashMap<String, String>>,
    state: State<'_, AppState>,
) -> serde_json::Value {
    let current = state.tables.lock().unwrap().clone();
    let opts = mapping_io::ImportOptions {
        auto_gen_code: auto_gen_code.unwrap_or(false),
        prefixes: prefixes.unwrap_or_default(),
    };
    let existing_ref = if mode == "append" {
        Some(&current)
    } else {
        None
    };
    let outcome = match mapping_io::import_mapping_file_with_options(
        Path::new(&path),
        &opts,
        existing_ref,
    ) {
        Ok(o) => o,
        Err(e) => return serde_json::json!({ "error": e }),
    };
    let policy = conflict_policy.as_deref().unwrap_or("keep_existing");
    let (merged, stats) =
        mapping_io::merge_tables_with_policy(&current, outcome.tables, &mode, policy);

    let pan = {
        let mut guard = state.pan_alias_code.lock().unwrap();
        if mode == "append" {
            for (k, v) in outcome.pan_alias_code {
                guard.insert(k, v);
            }
        } else {
            *guard = outcome.pan_alias_code;
        }
        guard.clone()
    };
    *state.tables.lock().unwrap() = merged.clone();

    let trimmed_save = save_path.trim();
    let target_save_path = if !trimmed_save.is_empty()
        && trimmed_save.to_lowercase().ends_with(".json")
    {
        PathBuf::from(trimmed_save)
    } else {
        config_dir().join("rules.json")
    };
    let target_save_str = target_save_path.to_string_lossy().into_owned();
    if let Err(e) = save_cfg_file(&target_save_path, &merged, &pan) {
        return serde_json::json!({ "error": e });
    }
    save_last_rules_path(&target_save_str);

    let counts = serde_json::json!({
        "rows": merged.rows.len(),
        "banks": merged.banks.len(),
        "others": merged.others.len(),
    });
    let tables_val = serde_json::to_value(&merged).unwrap_or_default();
    serde_json::json!({
        "tables": tables_val,
        "counts": counts,
        "added": stats.added,
        "updated": stats.updated,
        "skipped_dups": stats.skipped_dups,
        "generated_count": outcome.generated_count,
        "warnings": outcome.warnings,
        "source_kind": outcome.source_kind,
        "saved_path": target_save_str,
    })
}

#[tauri::command]
async fn pick_open_doc(app: AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = "last_input_dir";
        let picked = apply_last_dir(
            app.dialog()
                .file()
                .add_filter("Documents", &["docx", "xlsx", "pptx", "pdf", "txt", "csv", "md"]),
            key,
        )
        .blocking_pick_file()
        .and_then(|fp| fp.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
        remember_dir_for_path(key, &picked);
        picked
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn pick_dir(app: AppHandle, purpose: Option<String>) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let key = match purpose.as_deref() {
            Some("output") => "last_output_dir",
            Some("restore_input") => "last_restore_input_dir",
            Some("restore_output") => "last_restore_output_dir",
            _ => "last_input_dir",
        };
        let picked = apply_last_dir(app.dialog().file(), key)
            .blocking_pick_folder()
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        remember_dir_for_path(key, &picked);
        picked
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

#[derive(Debug, Deserialize, Default, Clone)]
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
    ignore_words: Vec<String>,
    #[serde(default)]
    ignore_tokens: Vec<String>,
    #[serde(default)]
    column_rules: HashMap<String, String>,
    #[serde(default)]
    strip_metadata: bool,
    #[serde(default)]
    verify_residue: bool,
    #[serde(default)]
    reject_on_residue: bool,
}

/// 按当前映射表、规则配置与界面选项构建替换引擎。
fn build_engine(
    tables: &Tables,
    pan: &HashMap<String, String>,
    patterns: &PatternConfig,
    opts: &DesensitizeOptions,
) -> Engine {
    let level = opts.level;
    let rules = rules_for_level(tables, pan, level);
    let mut extra_ignore = opts.ignore_words.clone();
    extra_ignore.extend(opts.ignore_tokens.iter().cloned());
    let sm = SensitiveMasker::from_patterns(
        patterns,
        level,
        if level == 1 {
            opts.builtins.clone()
        } else {
            None
        },
        if level == 1 {
            opts.custom_fields.clone()
        } else {
            Vec::new()
        },
        extra_ignore,
    );
    let sensitive_masker = if level == 1 || sm.has_rules() {
        Some(sm)
    } else {
        None
    };
    let name_masker = if (level == 1 || level == 2) && opts.enable_ner {
        let mut wl = opts.whitelist.clone();
        wl.extend(opts.ignore_words.iter().cloned());
        wl.extend(opts.ignore_tokens.iter().cloned());
        Some(NameMasker::from_patterns(
            &patterns.ner,
            &patterns.placeholder,
            wl,
        ))
    } else {
        None
    };
    let mut engine = Engine::new(rules, sensitive_masker, name_masker);
    if level == 1 {
        engine.column_rules = opts.column_rules.clone();
    }
    engine.strip_metadata = opts.strip_metadata;
    engine.ignore_tokens = opts.ignore_tokens.iter().cloned().collect();
    engine
}

fn collect_files(src_path: &Path) -> Result<(Vec<PathBuf>, PathBuf), String> {
    if !src_path.exists() {
        return Err(format!("路径不存在: {}", src_path.display()));
    }
    if src_path.is_file() {
        let parent = src_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        return Ok((vec![src_path.to_path_buf()], parent));
    }
    let mut list: Vec<PathBuf> = walkdir::WalkDir::new(src_path)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();
    list.sort();
    Ok((list, src_path.to_path_buf()))
}

#[tauri::command]
fn scan_input(
    input_path: String,
    options: Option<DesensitizeOptions>,
    state: State<'_, AppState>,
) -> serde_json::Value {
    let opts = options.unwrap_or_default();
    let tables = state.tables.lock().unwrap().clone();
    let pan = state.pan_alias_code.lock().unwrap().clone();
    let patterns = state.patterns.lock().unwrap().clone();
    let engine = build_engine(&tables, &pan, &patterns, &opts);
    let (files, _base) = match collect_files(Path::new(&input_path)) {
        Ok(v) => v,
        Err(e) => return serde_json::json!({ "error": e }),
    };
    let mut entries: std::collections::BTreeMap<(String, String), (usize, usize)> =
        std::collections::BTreeMap::new();
    let mut scanned_files = 0usize;
    let mut unreadable = Vec::new();
    for f in files {
        let fname = f.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        if fname.starts_with("~$") {
            continue;
        }
        match processors::extract_text(&f) {
            Ok(text) => {
                scanned_files += 1;
                for (label, value) in engine.discover(&text) {
                    let e = entries.entry((label, value)).or_insert((0, 0));
                    e.0 += 1;
                }
            }
            Err(e) => {
                unreadable.push(serde_json::json!({
                    "path": f.to_string_lossy(),
                    "reason": e,
                }));
            }
        }
    }
    let items: Vec<serde_json::Value> = entries
        .into_iter()
        .map(|((label, value), (count, _))| {
            serde_json::json!({
                "label": label,
                "value": value,
                "count": count,
            })
        })
        .collect();
    serde_json::json!({
        "items": items,
        "scanned_files": scanned_files,
        "unreadable": unreadable,
    })
}

#[tauri::command]
fn test_patterns(
    text: String,
    options: Option<DesensitizeOptions>,
    config_json: Option<String>,
    state: State<'_, AppState>,
) -> serde_json::Value {
    let opts = options.unwrap_or_default();
    let tables = state.tables.lock().unwrap().clone();
    let pan = state.pan_alias_code.lock().unwrap().clone();
    let patterns = match config_json {
        Some(ref raw) if !raw.trim().is_empty() => match serde_json::from_str::<PatternConfig>(raw) {
            Ok(cfg) => cfg,
            Err(e) => return serde_json::json!({ "error": format!("规则包格式错误: {}", e) }),
        },
        _ => state.patterns.lock().unwrap().clone(),
    };
    let engine = build_engine(&tables, &pan, &patterns, &opts);
    let hits: Vec<serde_json::Value> = engine
        .discover(&text)
        .into_iter()
        .map(|(label, value)| serde_json::json!({ "label": label, "value": value }))
        .collect();
    serde_json::json!({
        "hits": hits,
        "output": engine.apply(&text),
    })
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
    let patterns = state.patterns.lock().unwrap().clone();
    let engine = build_engine(&tables, &pan, &patterns, &opts);

    let level = opts.level;
    let verify_residue = opts.verify_residue;
    let reject_on_residue = opts.reject_on_residue;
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
        let mut rejected_by_residue = false;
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
            if verify_residue {
                let residues = check_residue(Path::new(&output_dir), &engine);
                let count = residues.len();
                obj.insert("residue_count".to_string(), serde_json::json!(count));
                obj.insert("residues".to_string(), serde_json::json!(residues));
                if reject_on_residue && count > 0 {
                    rejected_by_residue = true;
                    obj.insert(
                        "error".to_string(),
                        serde_json::Value::String(format!(
                            "残留复查发现 {} 个文件仍含敏感内容，已按设置拒绝输出",
                            count
                        )),
                    );
                }
            }
            if let Err(ref e) = res {
                obj.insert("error".to_string(), serde_json::Value::String(e.clone()));
            }
        }

        if let Some(st) = app_clone.try_state::<AppState>() {
            *st.last_logger.lock().unwrap() = Some(logger);
        }

        let ev = if res.is_err() || rejected_by_residue {
            "mask-fail"
        } else {
            "mask-done"
        };
        let _ = app_clone.emit(ev, summary);
    });

    serde_json::json!({ "started": true })
}

/// 输出目录残留复查：用同一组规则反查输出目录里的所有文件。
fn check_residue(output_dir: &Path, engine: &Engine) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(output_dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        let p = e.path();
        if p.file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.starts_with("还原钥匙_"))
            .unwrap_or(false)
        {
            continue;
        }
        if let Ok(text) = processors::extract_text(p) {
            let hits = engine.hit_count(&text);
            if hits > 0 {
                out.push(serde_json::json!({
                    "path": p.to_string_lossy(),
                    "hits": hits,
                }));
            }
        }
    }
    out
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
async fn check_update(app: AppHandle) -> serde_json::Value {
    let updater = match app
        .updater_builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(u) => u,
        Err(e) => return serde_json::json!({ "error": format!("初始化更新器失败: {}", e) }),
    };
    match updater.check().await {
        Ok(Some(update)) => {
            let info = serde_json::json!({
                "available": true,
                "current_version": update.current_version,
                "version": update.version,
                "notes": update.body.clone().unwrap_or_default(),
                "date": update.date.map(|d| d.to_string()),
            });
            let state = app.state::<AppState>();
            *state.pending_update.lock().unwrap() = Some(update);
            info
        }
        Ok(None) => serde_json::json!({
            "available": false,
            "current_version": VERSION,
        }),
        Err(e) => serde_json::json!({ "error": format!("检查更新失败: {}", e) }),
    }
}

#[tauri::command]
fn install_update(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let update = state.pending_update.lock().unwrap().take();
    let Some(update) = update else {
        return serde_json::json!({ "error": "请先检查更新" });
    };
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut downloaded: usize = 0usize;
        let res = update
            .download_and_install(
                |chunk, total| {
                    downloaded += chunk;
                    let _ = app_clone.emit(
                        "update-progress",
                        serde_json::json!({
                            "downloaded": downloaded,
                            "total": total,
                        }),
                    );
                },
                || {},
            )
            .await;
        match res {
            Ok(()) => {
                let _ = app_clone.emit("update-done", serde_json::json!({ "restarting": true }));
                // Windows 下安装器会自行退出并重启应用；macOS 需要主动重启
                #[cfg(target_os = "macos")]
                app_clone.restart();
            }
            Err(e) => {
                let _ = app_clone.emit(
                    "update-error",
                    serde_json::json!({ "error": e.to_string() }),
                );
            }
        }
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
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .setup(|app| {
            diag::step("进入 Tauri setup 回调", true, "");
            {
                let st = app.state::<AppState>();
                let mut pat_path = default_patterns_path();
                if let Some(last) = load_last_patterns_path() {
                    let p = PathBuf::from(last);
                    if p.is_file() {
                        pat_path = p;
                    }
                }
                let cfg = load_patterns(Some(&pat_path));
                *st.patterns.lock().unwrap() = cfg;
                *st.patterns_path.lock().unwrap() = pat_path.to_string_lossy().into_owned();
                // 启动时确定本机映射表路径：程序同级 config/rules.json 优先
                let mut rules_path = config_dir().join("rules.json");
                if !rules_path.exists() {
                    if let Some(last) = load_last_rules_path() {
                        let p = PathBuf::from(last);
                        if p.exists() {
                            rules_path = p;
                        }
                    }
                }
                *st.initial_rules_path.lock().unwrap() =
                    rules_path.to_string_lossy().into_owned();
            }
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
            pick_open_mapping,
            pick_save_xlsx,
            pick_save_json,
            export_mapping_template,
            export_mapping_file,
            preview_mapping_import,
            import_mapping_file,
            pick_open_doc,
            pick_dir,
            inspect_xlsx_columns,
            start_desensitize,
            restore_text,
            start_restore,
            open_dir,
            open_logs_dir,
            get_patterns,
            reset_builtin_patterns,
            save_patterns,
            load_patterns_file,
            scan_input,
            test_patterns,
            check_update,
            install_update,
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
