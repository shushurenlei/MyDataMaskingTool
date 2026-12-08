pub mod docx;
pub mod pdf;
pub mod txt;
pub mod xlsx;

use crate::engine::Engine;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ProcessResult {
    pub status: String,
    pub hits: usize,
    pub reason: String,
}

#[derive(Debug)]
pub enum ProcError {
    Skip(String),
    Fail(String),
}

pub fn process_by_ext(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "txt" => txt::process(src, dst, engine),
        "docx" => docx::process(src, dst, engine),
        "xlsx" => xlsx::process(src, dst, engine),
        "pdf" => pdf::process(src, dst, engine),
        _ => Err(ProcError::Skip("不支持的格式".to_string())),
    }
}
