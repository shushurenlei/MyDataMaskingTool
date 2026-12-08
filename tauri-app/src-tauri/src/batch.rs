use crate::engine::Engine;
use crate::logger::{LogRecord, Logger};
use crate::processors::{process_by_ext, ProcError};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

fn safe_name(s: &str) -> String {
    s.replace('/', "_").replace('\\', "_")
}

pub fn desensitize_rel_path(rel: &Path, engine: &Engine) -> PathBuf {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        if let Component::Normal(os) = comp {
            parts.push(os.to_string_lossy().into_owned());
        }
    }
    if parts.is_empty() {
        return rel.to_path_buf();
    }
    let last_idx = parts.len() - 1;
    let mut out = PathBuf::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i < last_idx {
            out.push(safe_name(&engine.apply(&part)));
        } else {
            let p = Path::new(&part);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(&part);
            let ext = p.extension().and_then(|s| s.to_str());
            let new_stem = safe_name(&engine.apply(stem));
            let new_name = match ext {
                Some(e) if !e.is_empty() => format!("{}.{}", new_stem, e),
                _ => new_stem,
            };
            out.push(new_name);
        }
    }
    out
}

fn unique_dst(dst: PathBuf, used: &mut HashSet<String>) -> PathBuf {
    let key = dst.to_string_lossy().to_lowercase();
    if used.insert(key) {
        return dst;
    }
    let parent = dst.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let stem = dst
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = dst.extension().and_then(|s| s.to_str()).map(|s| s.to_string());
    let mut seq = 1usize;
    loop {
        let name = match &ext {
            Some(e) if !e.is_empty() => format!("{}_{}.{}", stem, seq, e),
            _ => format!("{}_{}", stem, seq),
        };
        let cand = parent.join(name);
        let ckey = cand.to_string_lossy().to_lowercase();
        if used.insert(ckey) {
            return cand;
        }
        seq += 1;
    }
}

pub fn process_batch<F>(
    src_path: &Path,
    out_dir: &Path,
    engine: &Engine,
    logger: &mut Logger,
    mut progress_cb: F,
) -> Result<(), String>
where
    F: FnMut(usize, usize, &LogRecord),
{
    if !src_path.exists() {
        return Err(format!("输入路径不存在: {}", src_path.display()));
    }
    let (files, base): (Vec<PathBuf>, PathBuf) = if src_path.is_file() {
        let parent = src_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        (vec![src_path.to_path_buf()], parent)
    } else {
        let list: Vec<PathBuf> = WalkDir::new(src_path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .collect();
        (list, src_path.to_path_buf())
    };

    let total = files.len();
    let mut used = HashSet::new();

    for (idx, file) in files.into_iter().enumerate() {
        let src_str = file.to_string_lossy().into_owned();
        let fname = file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();

        let rec = if fname.starts_with("~$") {
            logger.log(&src_str, "skipped", 0, "Office 临时锁文件")
        } else {
            let rel = file.strip_prefix(&base).unwrap_or(&file);
            let dst_rel = desensitize_rel_path(rel, engine);
            let dst = unique_dst(out_dir.join(dst_rel), &mut used);
            if let Some(parent) = dst.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    let r = logger.log(&src_str, "failed", 0, &format!("创建输出目录失败: {}", e));
                    progress_cb(idx + 1, total, &r);
                    continue;
                }
            }
            match process_by_ext(&file, &dst, engine) {
                Ok(res) => logger.log(&src_str, &res.status, res.hits, &res.reason),
                Err(ProcError::Skip(reason)) => logger.log(&src_str, "skipped", 0, &reason),
                Err(ProcError::Fail(reason)) => logger.log(&src_str, "failed", 0, &reason),
            }
        };
        progress_cb(idx + 1, total, &rec);
    }
    Ok(())
}
