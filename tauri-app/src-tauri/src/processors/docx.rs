use crate::engine::Engine;
use crate::processors::{is_metadata_part, sanitize_metadata_xml, ProcError, ProcessResult};
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

fn is_target_xml(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "word/document.xml"
        || lower == "word/footnotes.xml"
        || lower == "word/endnotes.xml"
        || lower == "word/comments.xml"
        || (lower.starts_with("word/header") && lower.ends_with(".xml"))
        || (lower.starts_with("word/footer") && lower.ends_with(".xml"))
}

fn process_word_xml(xml: &[u8], engine: &Engine) -> Result<(Vec<u8>, usize), String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::with_capacity(xml.len())));

    let mut total_hits = 0usize;
    let mut in_para = false;
    let mut para_depth = 0usize;
    let mut para_events: Vec<Event<'static>> = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(ev) => {
                let owned = ev.into_owned();
                if !in_para {
                    if let Event::Start(ref e) = owned {
                        if e.name().as_ref() == b"w:p" {
                            in_para = true;
                            para_depth = 1;
                            para_events.clear();
                            para_events.push(owned);
                            buf.clear();
                            continue;
                        }
                    }
                    writer.write_event(owned).map_err(|e| e.to_string())?;
                } else {
                    match &owned {
                        Event::Start(e) if e.name().as_ref() == b"w:p" => para_depth += 1,
                        Event::End(e) if e.name().as_ref() == b"w:p" => para_depth -= 1,
                        _ => {}
                    }
                    para_events.push(owned);
                    if para_depth == 0 {
                        let hits = flush_paragraph(&para_events, engine, &mut writer)?;
                        total_hits += hits;
                        para_events.clear();
                        in_para = false;
                    }
                }
            }
            Err(e) => return Err(format!("XML 解析失败: {}", e)),
        }
        buf.clear();
    }

    Ok((writer.into_inner().into_inner(), total_hits))
}

/// 段落级聚合 <w:t> 文本替换：合并同一段落内所有 <w:t>，命中后写回首个 <w:t> 并清空其余 <w:t>。
fn flush_paragraph(
    events: &[Event<'static>],
    engine: &Engine,
    writer: &mut Writer<Cursor<Vec<u8>>>,
) -> Result<usize, String> {
    // 收集所有 <w:t> 的文本
    let mut full_text = String::new();
    let mut t_count = 0usize;
    let mut in_t = false;
    for ev in events {
        match ev {
            Event::Start(e) if e.name().as_ref() == b"w:t" => {
                in_t = true;
                t_count += 1;
            }
            Event::End(e) if e.name().as_ref() == b"w:t" => {
                in_t = false;
            }
            Event::Text(t) if in_t => {
                let unesc = t.unescape().map_err(|e| e.to_string())?;
                full_text.push_str(&unesc);
            }
            _ => {}
        }
    }

    if t_count == 0 || full_text.is_empty() {
        for ev in events {
            writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
        }
        return Ok(0);
    }

    let replaced = engine.apply(&full_text);
    if replaced == full_text {
        for ev in events {
            writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
        }
        return Ok(0);
    }

    let hits = engine.hit_count(&full_text);
    let mut seen_first_t = false;
    let mut inside_t = false;
    for ev in events {
        match ev {
            Event::Start(e) if e.name().as_ref() == b"w:t" => {
                inside_t = true;
                if !seen_first_t {
                    seen_first_t = true;
                    let mut start = BytesStart::new("w:t");
                    start.push_attribute(("xml:space", "preserve"));
                    writer.write_event(Event::Start(start)).map_err(|e| e.to_string())?;
                    writer
                        .write_event(Event::Text(BytesText::new(&replaced)))
                        .map_err(|e| e.to_string())?;
                } else {
                    writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
                }
            }
            Event::End(e) if e.name().as_ref() == b"w:t" => {
                inside_t = false;
                writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
            }
            Event::Text(_) if inside_t => {
                // 已写回首个 <w:t>，跳过原文本节点
            }
            _ => {
                writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
            }
        }
    }

    Ok(hits)
}

pub fn process(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    let f = File::open(src).map_err(|e| ProcError::Fail(format!("无法打开 docx: {}", e)))?;
    let mut archive =
        ZipArchive::new(f).map_err(|e| ProcError::Fail(format!("无法解析 docx: {}", e)))?;

    let out_file =
        File::create(dst).map_err(|e| ProcError::Fail(format!("无法创建输出 docx: {}", e)))?;
    let mut zip_out = ZipWriter::new(out_file);
    let mut total_hits = 0usize;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| ProcError::Fail(format!("读取 docx 条目失败: {}", e)))?;
        let name = entry.name().to_string();
        if entry.is_dir() {
            continue;
        }
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| ProcError::Fail(format!("读取 docx 内容失败: {}", e)))?;

        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip_out
            .start_file(&name, opts)
            .map_err(|e| ProcError::Fail(e.to_string()))?;

        if is_target_xml(&name) {
            let (new_xml, hits) = process_word_xml(&data, engine)
                .map_err(|e| ProcError::Fail(format!("处理 {} 失败: {}", name, e)))?;
            total_hits += hits;
            zip_out
                .write_all(&new_xml)
                .map_err(|e| ProcError::Fail(e.to_string()))?;
        } else if engine.strip_metadata && is_metadata_part(&name) {
            let clean = sanitize_metadata_xml(&data);
            zip_out
                .write_all(&clean)
                .map_err(|e| ProcError::Fail(e.to_string()))?;
        } else {
            zip_out
                .write_all(&data)
                .map_err(|e| ProcError::Fail(e.to_string()))?;
        }
    }

    zip_out
        .finish()
        .map_err(|e| ProcError::Fail(format!("保存 docx 失败: {}", e)))?;

    Ok(ProcessResult {
        status: "ok".to_string(),
        hits: total_hits,
        reason: String::new(),
    })
}
