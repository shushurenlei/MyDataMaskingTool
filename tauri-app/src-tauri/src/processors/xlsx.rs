use crate::engine::Engine;
use crate::processors::{is_metadata_part, sanitize_metadata_xml, ProcError, ProcessResult};
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

fn norm_zip_name(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_string()
}

fn parse_shared_strings(xml: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut list = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => match e.name().as_ref() {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.name().as_ref() {
                b"si" => {
                    list.push(cur.clone());
                    in_si = false;
                    in_t = false;
                }
                b"t" => in_t = false,
                _ => {}
            },
            Ok(Event::Text(t)) if in_si && in_t => {
                cur.push_str(&t.unescape().map_err(|e| e.to_string())?);
            }
            Err(e) => return Err(e.to_string()),
            _ => {}
        }
        buf.clear();
    }
    Ok(list)
}

fn replace_shared_strings_xml(xml: &[u8], engine: &Engine) -> Result<(Vec<u8>, usize), String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::with_capacity(xml.len())));

    let mut total_hits = 0usize;
    let mut in_si = false;
    let mut si_events: Vec<Event<'static>> = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(ev) => {
                let owned = ev.into_owned();
                if !in_si {
                    if let Event::Start(ref e) = owned {
                        if e.name().as_ref() == b"si" {
                            in_si = true;
                            si_events.clear();
                            si_events.push(owned);
                            buf.clear();
                            continue;
                        }
                    }
                    writer.write_event(owned).map_err(|e| e.to_string())?;
                } else {
                    let is_end = matches!(&owned, Event::End(e) if e.name().as_ref() == b"si");
                    si_events.push(owned);
                    if is_end {
                        total_hits += flush_si(&si_events, engine, &mut writer)?;
                        si_events.clear();
                        in_si = false;
                    }
                }
            }
            Err(e) => return Err(e.to_string()),
        }
        buf.clear();
    }
    Ok((writer.into_inner().into_inner(), total_hits))
}

fn flush_si(
    events: &[Event<'static>],
    engine: &Engine,
    writer: &mut Writer<Cursor<Vec<u8>>>,
) -> Result<usize, String> {
    let mut full = String::new();
    let mut in_t = false;
    let mut has_t = false;
    for ev in events {
        match ev {
            Event::Start(e) if e.name().as_ref() == b"t" => {
                in_t = true;
                has_t = true;
            }
            Event::End(e) if e.name().as_ref() == b"t" => in_t = false,
            Event::Text(t) if in_t => {
                full.push_str(&t.unescape().map_err(|e| e.to_string())?);
            }
            _ => {}
        }
    }
    if !has_t || full.is_empty() {
        for ev in events {
            writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
        }
        return Ok(0);
    }
    let replaced = engine.apply(&full);
    if replaced == full {
        for ev in events {
            writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
        }
        return Ok(0);
    }
    let hits = engine.hit_count(&full);
    // 用简单 <si><t xml:space="preserve">replaced</t></si> 写回
    writer
        .write_event(Event::Start(BytesStart::new("si")))
        .map_err(|e| e.to_string())?;
    let mut t_start = BytesStart::new("t");
    t_start.push_attribute(("xml:space", "preserve"));
    writer
        .write_event(Event::Start(t_start))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::Text(BytesText::new(&replaced)))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("t")))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("si")))
        .map_err(|e| e.to_string())?;
    Ok(hits)
}

fn col_letters(cell_ref: &str) -> String {
    cell_ref
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect()
}

fn row_number(cell_ref: &str) -> usize {
    cell_ref
        .chars()
        .skip_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn attr_str(e: &BytesStart, key: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == key {
            return a.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    None
}

/// 处理工作表 XML：
/// - 常规模式（!has_col_rules）：仅处理 inlineStr（sharedStrings 已统一处理）
/// - 一级按列自定义模式（has_col_rules）：逐单元格按首行表头应用 keep/reversible/mask_last4/auto
fn process_sheet_xml(
    xml: &[u8],
    shared_strings: &[String],
    engine: &Engine,
    has_col_rules: bool,
) -> Result<(Vec<u8>, usize), String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::with_capacity(xml.len())));

    let mut total_hits = 0usize;
    let mut headers: HashMap<String, String> = HashMap::new();
    let mut in_cell = false;
    let mut cell_events: Vec<Event<'static>> = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(ev) => {
                let owned = ev.into_owned();
                if !in_cell {
                    if let Event::Start(ref e) = owned {
                        if e.name().as_ref() == b"c" {
                            in_cell = true;
                            cell_events.clear();
                            cell_events.push(owned);
                            buf.clear();
                            continue;
                        }
                    }
                    writer.write_event(owned).map_err(|e| e.to_string())?;
                } else {
                    let is_end = matches!(&owned, Event::End(e) if e.name().as_ref() == b"c");
                    cell_events.push(owned);
                    if is_end {
                        total_hits += flush_cell(
                            &cell_events,
                            shared_strings,
                            engine,
                            has_col_rules,
                            &mut headers,
                            &mut writer,
                        )?;
                        cell_events.clear();
                        in_cell = false;
                    }
                }
            }
            Err(e) => return Err(e.to_string()),
        }
        buf.clear();
    }

    Ok((writer.into_inner().into_inner(), total_hits))
}

fn extract_cell_value(events: &[Event<'static>], shared_strings: &[String]) -> (String, String, bool, Option<String>) {
    let mut cell_ref = String::new();
    let mut cell_type = String::new();
    let mut has_formula = false;
    let mut raw_val = String::new();
    let mut in_v = false;
    let mut in_t = false;

    for ev in events {
        match ev {
            Event::Start(e) => match e.name().as_ref() {
                b"c" => {
                    cell_ref = attr_str(e, b"r").unwrap_or_default();
                    cell_type = attr_str(e, b"t").unwrap_or_default();
                }
                b"f" => has_formula = true,
                b"v" => in_v = true,
                b"t" => in_t = true,
                _ => {}
            },
            Event::Empty(e) if e.name().as_ref() == b"f" => has_formula = true,
            Event::End(e) => match e.name().as_ref() {
                b"v" => in_v = false,
                b"t" => in_t = false,
                _ => {}
            },
            Event::Text(t) if in_v || in_t => {
                if let Ok(u) = t.unescape() {
                    raw_val.push_str(&u);
                }
            }
            _ => {}
        }
    }

    let text = if cell_type == "s" {
        raw_val
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|idx| shared_strings.get(idx).cloned())
    } else if !raw_val.is_empty() {
        Some(raw_val)
    } else {
        None
    };

    (cell_ref, cell_type, has_formula, text)
}

fn write_inline_str_cell(
    orig_start: &BytesStart,
    new_val: &str,
    writer: &mut Writer<Cursor<Vec<u8>>>,
) -> Result<(), String> {
    let mut c_start = BytesStart::new("c");
    for a in orig_start.attributes().flatten() {
        if a.key.as_ref() != b"t" {
            c_start.push_attribute((a.key.as_ref(), a.value.as_ref()));
        }
    }
    c_start.push_attribute(("t", "inlineStr"));
    writer
        .write_event(Event::Start(c_start))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::Start(BytesStart::new("is")))
        .map_err(|e| e.to_string())?;
    let mut t_start = BytesStart::new("t");
    t_start.push_attribute(("xml:space", "preserve"));
    writer
        .write_event(Event::Start(t_start))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::Text(BytesText::new(new_val)))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("t")))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("is")))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("c")))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn flush_cell(
    events: &[Event<'static>],
    shared_strings: &[String],
    engine: &Engine,
    has_col_rules: bool,
    headers: &mut HashMap<String, String>,
    writer: &mut Writer<Cursor<Vec<u8>>>,
) -> Result<usize, String> {
    let (cell_ref, cell_type, has_formula, val_opt) = extract_cell_value(events, shared_strings);
    let rnum = row_number(&cell_ref);
    let col = col_letters(&cell_ref);

    if rnum == 1 {
        if let Some(ref v) = val_opt {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                headers.insert(col.clone(), trimmed.to_string());
            }
        }
    }

    if has_formula {
        for ev in events {
            writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
        }
        return Ok(0);
    }

    let orig_start = match events.first() {
        Some(Event::Start(e)) => e,
        _ => {
            for ev in events {
                writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
            }
            return Ok(0);
        }
    };

    if has_col_rules && rnum > 1 {
        if let Some(ref val) = val_opt {
            let col_name = headers.get(&col).cloned().unwrap_or_default();
            let mode = engine
                .column_rules
                .get(&col_name)
                .map(|s| s.as_str())
                .unwrap_or("auto");
            if mode == "keep" {
                for ev in events {
                    writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
                }
                return Ok(0);
            }
            if let Some(ref sm) = engine.sensitive_masker {
                if mode == "reversible" {
                    let s = val.trim();
                    if !s.is_empty() {
                        let prefix = if col_name.is_empty() {
                            "字段_".to_string()
                        } else {
                            format!("{}_", col_name)
                        };
                        let code = sm.code_for(s, &prefix);
                        write_inline_str_cell(orig_start, &code, writer)?;
                        return Ok(1);
                    }
                } else if mode == "mask_last4" {
                    let s = val.trim();
                    if !s.is_empty() {
                        let prefix = if col_name.is_empty() {
                            "账号_".to_string()
                        } else {
                            format!("{}_", col_name)
                        };
                        let code = sm.mask_last4(s, &prefix);
                        write_inline_str_cell(orig_start, &code, writer)?;
                        return Ok(1);
                    }
                }
            }
            // auto 模式：对字符串单元格应用 engine
            if matches!(cell_type.as_str(), "s" | "inlineStr" | "str") {
                let replaced = engine.apply(val);
                if replaced != *val {
                    let hits = engine.hit_count(val);
                    write_inline_str_cell(orig_start, &replaced, writer)?;
                    return Ok(hits);
                }
            }
        }
    } else if matches!(cell_type.as_str(), "inlineStr" | "str") {
        if let Some(ref val) = val_opt {
            let replaced = engine.apply(val);
            if replaced != *val {
                let hits = engine.hit_count(val);
                write_inline_str_cell(orig_start, &replaced, writer)?;
                return Ok(hits);
            }
        }
    }

    for ev in events {
        writer.write_event(ev.clone()).map_err(|e| e.to_string())?;
    }
    Ok(0)
}

pub fn inspect_xlsx_headers(src: &Path) -> Result<Vec<String>, String> {
    let f = File::open(src).map_err(|e| format!("无法打开 xlsx: {}", e))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("无法解析 xlsx: {}", e))?;

    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = norm_zip_name(entry.name());
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        entries.insert(name, data);
    }

    let shared_strings = entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("xl/sharedStrings.xml"))
        .map(|(_, v)| parse_shared_strings(v))
        .transpose()?
        .unwrap_or_default();

    let mut seen = Vec::new();
    let mut sheet_names: Vec<String> = entries
        .keys()
        .filter(|k| {
            let l = k.to_lowercase();
            l.starts_with("xl/worksheets/sheet") && l.ends_with(".xml")
        })
        .cloned()
        .collect();
    sheet_names.sort();

    for name in sheet_names {
        let xml = &entries[&name];
        let mut reader = Reader::from_reader(xml.as_slice());
        reader.config_mut().trim_text(false);
        let mut in_cell = false;
        let mut cell_events: Vec<Event<'static>> = Vec::new();
        let mut buf = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,
                Ok(ev) => {
                    let owned = ev.into_owned();
                    if !in_cell {
                        if let Event::Start(ref e) = owned {
                            if e.name().as_ref() == b"c" {
                                in_cell = true;
                                cell_events.clear();
                                cell_events.push(owned);
                            }
                        }
                    } else {
                        let is_end = matches!(&owned, Event::End(e) if e.name().as_ref() == b"c");
                        cell_events.push(owned);
                        if is_end {
                            let (cref, _, _, val) =
                                extract_cell_value(&cell_events, &shared_strings);
                            if row_number(&cref) == 1 {
                                if let Some(v) = val {
                                    let s = v.trim().to_string();
                                    if !s.is_empty() && !seen.contains(&s) {
                                        seen.push(s);
                                    }
                                }
                            }
                            cell_events.clear();
                            in_cell = false;
                        }
                    }
                }
                Err(_) => break,
            }
            buf.clear();
        }
    }
    Ok(seen)
}

pub fn process(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    let f = File::open(src).map_err(|e| ProcError::Fail(format!("无法打开 xlsx: {}", e)))?;
    let mut archive =
        ZipArchive::new(f).map_err(|e| ProcError::Fail(format!("无法解析 xlsx: {}", e)))?;

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| ProcError::Fail(format!("读取 xlsx 条目失败: {}", e)))?;
        if entry.is_dir() {
            continue;
        }
        let mut name = norm_zip_name(entry.name());
        if name.eq_ignore_ascii_case("[Content_Types].xml") {
            name = "[Content_Types].xml".to_string();
        }
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| ProcError::Fail(format!("读取 xlsx 内容失败: {}", e)))?;
        entries.push((name, data));
    }

    let has_col_rules = !engine.column_rules.is_empty();
    let shared_strings = entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("xl/sharedStrings.xml"))
        .map(|(_, v)| parse_shared_strings(v))
        .transpose()
        .map_err(|e| ProcError::Fail(format!("解析 sharedStrings 失败: {}", e)))?
        .unwrap_or_default();

    let out_file =
        File::create(dst).map_err(|e| ProcError::Fail(format!("无法创建输出 xlsx: {}", e)))?;
    let mut zip_out = ZipWriter::new(out_file);
    let mut total_hits = 0usize;

    for (name, data) in entries {
        let lower = name.to_lowercase();
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip_out
            .start_file(&name, opts)
            .map_err(|e| ProcError::Fail(e.to_string()))?;

        if !has_col_rules && lower == "xl/sharedstrings.xml" {
            let (new_xml, hits) = replace_shared_strings_xml(&data, engine)
                .map_err(|e| ProcError::Fail(format!("处理 sharedStrings 失败: {}", e)))?;
            total_hits += hits;
            zip_out
                .write_all(&new_xml)
                .map_err(|e| ProcError::Fail(e.to_string()))?;
        } else if lower.starts_with("xl/worksheets/sheet") && lower.ends_with(".xml") {
            let (new_xml, hits) = process_sheet_xml(&data, &shared_strings, engine, has_col_rules)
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
        .map_err(|e| ProcError::Fail(format!("保存 xlsx 失败: {}", e)))?;

    Ok(ProcessResult {
        status: "ok".to_string(),
        hits: total_hits,
        reason: String::new(),
    })
}


/// 提取 xlsx 文本（sharedStrings + 所有工作表字符串），供审阅与残留检查用。
pub fn extract_text(src: &Path) -> Result<String, String> {
    let f = File::open(src).map_err(|e| format!("无法打开 xlsx: {}", e))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("无法解析 xlsx: {}", e))?;
    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = norm_zip_name(entry.name()).to_lowercase();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        entries.insert(name, data);
    }
    let mut out = String::new();
    if let Some(xml) = entries.get("xl/sharedstrings.xml") {
        if let Ok(list) = parse_shared_strings(xml) {
            for s in list {
                out.push_str(&s);
                out.push('\n');
            }
        }
    }
    let mut sheet_names: Vec<&String> = entries
        .keys()
        .filter(|k| k.starts_with("xl/worksheets/sheet") && k.ends_with(".xml"))
        .collect();
    sheet_names.sort();
    for name in sheet_names {
        let xml = &entries[name];
        let mut reader = Reader::from_reader(xml.as_slice());
        reader.config_mut().trim_text(false);
        let mut in_t = false;
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,
                Ok(Event::Start(e)) if e.name().as_ref() == b"t" => in_t = true,
                Ok(Event::End(e)) if e.name().as_ref() == b"t" => {
                    in_t = false;
                    out.push('\n');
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
