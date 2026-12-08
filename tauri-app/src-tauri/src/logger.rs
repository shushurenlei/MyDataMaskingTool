use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogRecord {
    pub time: String,
    pub path: String,
    pub status: String,
    pub hits: usize,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Logger {
    pub records: Vec<LogRecord>,
}

impl Logger {
    pub fn log(&mut self, path: &str, status: &str, hits: usize, reason: &str) -> LogRecord {
        let rec = LogRecord {
            time: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            path: path.to_string(),
            status: status.to_string(),
            hits,
            reason: reason.to_string(),
        };
        self.records.push(rec.clone());
        rec
    }

    pub fn summary(&self) -> HashMap<String, usize> {
        let mut map = HashMap::new();
        for r in &self.records {
            *map.entry(r.status.clone()).or_insert(0) += 1;
        }
        map
    }

    pub fn export_csv(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = String::from("\u{feff}time,path,status,hits,reason\r\n");
        for r in &self.records {
            out.push_str(&format!(
                "{},{},{},{},{}\r\n",
                csv_escape(&r.time),
                csv_escape(&r.path),
                csv_escape(&r.status),
                r.hits,
                csv_escape(&r.reason),
            ));
        }
        fs::write(path, out).map_err(|e| format!("写入日志失败: {}", e))
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}
