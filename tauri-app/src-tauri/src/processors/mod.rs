pub mod docx;
pub mod pdf;
pub mod pptx;
pub mod txt;
pub mod xlsx;

use crate::engine::Engine;
use quick_xml::events::Event;
use quick_xml::{Reader, Writer};
use std::io::{Cursor, Read};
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

const PERSONAL_META_TAGS: &[&str] = &[
    "creator",
    "lastModifiedBy",
    "title",
    "subject",
    "description",
    "keywords",
    "category",
    "company",
    "manager",
    "lastPrinted",
];

fn local_name(raw: &[u8]) -> &[u8] {
    match raw.iter().rposition(|b| *b == b':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}

/// 清理 OOXML 元数据（docProps/core.xml / app.xml）中的作者、标题、公司等字段。
/// 仅在用户勾选“清理文档元数据”时调用。
pub fn sanitize_metadata_xml(xml: &[u8]) -> Vec<u8> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::with_capacity(xml.len())));
    let mut buf = Vec::new();
    let mut skip_tag: Option<Vec<u8>> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(ev) => match &ev {
                Event::Start(e) => {
                    let name = e.name();
                    let local = local_name(name.as_ref());
                    let is_meta = PERSONAL_META_TAGS
                        .iter()
                        .any(|t| local.eq_ignore_ascii_case(t.as_bytes()));
                    if is_meta {
                        skip_tag = Some(local.to_vec());
                        let _ = writer.write_event(Event::Start(e.clone()));
                    } else {
                        let _ = writer.write_event(ev.borrow());
                    }
                }
                Event::End(e) => {
                    let name = e.name();
                    let local = local_name(name.as_ref());
                    if let Some(ref t) = skip_tag {
                        if local.eq_ignore_ascii_case(t) {
                            let _ = writer.write_event(ev.borrow());
                            skip_tag = None;
                            buf.clear();
                            continue;
                        }
                    }
                    let _ = writer.write_event(ev.borrow());
                }
                Event::Text(_) => {
                    if skip_tag.is_none() {
                        let _ = writer.write_event(ev.borrow());
                    }
                }
                _ => {
                    if skip_tag.is_none() {
                        let _ = writer.write_event(ev.borrow());
                    }
                }
            },
            Err(_) => return xml.to_vec(),
        }
        buf.clear();
    }
    writer.into_inner().into_inner()
}

pub fn is_metadata_part(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "docprops/core.xml" || lower == "docprops/app.xml"
}

pub fn process_by_ext(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "txt" | "csv" | "md" => txt::process(src, dst, engine),
        "docx" => docx::process(src, dst, engine),
        "xlsx" => xlsx::process(src, dst, engine),
        "pdf" => pdf::process(src, dst, engine),
        "pptx" => pptx::process(src, dst, engine),
        _ => Err(ProcError::Skip("不支持的格式".to_string())),
    }
}

/// 提取文件文本（审阅扫描与残留复查用）。不修改文件。
pub fn extract_text(src: &Path) -> Result<String, String> {
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "txt" | "csv" | "md" => txt::read_text(src),
        "docx" => zip_xml_text(src, &["word/document.xml", "word/header", "word/footer", "word/footnotes", "word/endnotes", "word/comments"], &["w:t"]),
        "pptx" => zip_xml_text(src, &["ppt/slides/", "ppt/notesSlides/"], &["a:t"]),
        "xlsx" => xlsx::extract_text(src),
        "pdf" => pdf::extract_text(src),
        _ => Err("不支持的格式".to_string()),
    }
}

fn zip_xml_text(src: &Path, prefixes: &[&str], tags: &[&str]) -> Result<String, String> {
    let f = std::fs::File::open(src).map_err(|e| format!("打开文件失败: {}", e))?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("解析压缩包失败: {}", e))?;
    let mut out = String::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_lowercase();
        let hit = prefixes.iter().any(|p| {
            if p.ends_with('/') {
                name.starts_with(p)
            } else {
                name == *p || (name.starts_with(p) && name.ends_with(".xml"))
            }
        });
        if !hit {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        let mut reader = Reader::from_reader(data.as_slice());
        let mut buf = Vec::new();
        let mut in_t = false;
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,
                Ok(Event::Start(e)) => {
                    let qname = e.name();
                    let local = local_name(qname.as_ref());
                    if tags.iter().any(|t| t.rsplit(':').next() == Some(std::str::from_utf8(local).unwrap_or(""))) {
                        in_t = true;
                    }
                }
                Ok(Event::End(e)) => {
                    let qname = e.name();
                    let local = local_name(qname.as_ref());
                    if tags.iter().any(|t| t.rsplit(':').next() == Some(std::str::from_utf8(local).unwrap_or(""))) {
                        in_t = false;
                        out.push('\n');
                    }
                }
                Ok(Event::Text(t)) if in_t => {
                    if let Ok(u) = t.unescape() {
                        out.push_str(&u);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
            buf.clear();
        }
    }
    Ok(out)
}
