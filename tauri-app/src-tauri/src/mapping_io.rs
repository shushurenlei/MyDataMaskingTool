use crate::mapping::{load_config, BankRow, CompanyRow, OtherRow, Tables};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MAX_DETAILED_WARNINGS: usize = 20;
const MAX_GENERATED_SAMPLES: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MappingConflict {
    pub category: String,
    pub key: String,
    pub existing_code: String,
    pub incoming_code: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneratedCodeSample {
    pub category: String,
    pub name: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportOptions {
    #[serde(default)]
    pub auto_gen_code: bool,
    #[serde(default)]
    pub prefixes: HashMap<String, String>,
}

impl ImportOptions {
    fn prefix_for(&self, key: &str) -> String {
        let default = match key {
            "rows" => "公司_",
            "banks" => "银行_",
            "others" => "其他_",
            _ => "代号_",
        };
        self.prefixes
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportOutcome {
    pub tables: Tables,
    pub pan_alias_code: HashMap<String, String>,
    pub warnings: Vec<String>,
    pub source_kind: String,
    pub missing_code_count: usize,
    pub generated_count: usize,
    pub generated_samples: Vec<GeneratedCodeSample>,
}

#[derive(Debug, Clone, Default)]
pub struct MergeStats {
    pub added: usize,
    pub updated: usize,
    pub skipped_dups: usize,
}

struct SheetSpec {
    name: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    col_widths: Vec<f64>,
    /// Cell style index for data cells (0 = default, 2 = text `@`).
    data_style: u32,
    /// Optional 1-based column indices whose `<col>` tag carries `style="2"`.
    text_cols: Vec<usize>,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Strip illegal XML 1.0 control characters while preserving tab/LF/CR.
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn col_index_to_letters(mut idx: usize) -> String {
    let mut letters = Vec::new();
    loop {
        let rem = idx % 26;
        letters.push((b'A' + rem as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    letters.into_iter().rev().collect()
}

fn col_letters_to_index(letters: &str) -> Option<usize> {
    if letters.is_empty() {
        return None;
    }
    let mut idx = 0usize;
    for b in letters.bytes() {
        let upper = b.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        idx = idx * 26 + ((upper - b'A') as usize + 1);
    }
    idx.checked_sub(1)
}

fn parse_cell_ref(cell_ref: &str) -> (Option<usize>, Option<usize>) {
    let mut col_part = String::new();
    let mut row_part = String::new();
    for ch in cell_ref.chars() {
        if ch.is_ascii_alphabetic() {
            if row_part.is_empty() {
                col_part.push(ch);
            }
        } else if ch.is_ascii_digit() {
            row_part.push(ch);
        }
    }
    let col = col_letters_to_index(&col_part);
    let row = row_part.parse::<usize>().ok();
    (col, row)
}

fn build_content_types_xml(sheet_count: usize) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
"#,
    );
    for i in 1..=sheet_count {
        s.push_str(&format!(
            "  <Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>\n",
            i
        ));
    }
    s.push_str("</Types>");
    s
}

fn build_root_rels_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#
}

fn build_workbook_xml(sheets: &[SheetSpec]) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
"#,
    );
    for (idx, sheet) in sheets.iter().enumerate() {
        let id = idx + 1;
        s.push_str(&format!(
            "    <sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>\n",
            xml_escape(&sheet.name),
            id,
            id
        ));
    }
    s.push_str("  </sheets>\n</workbook>");
    s
}

fn build_workbook_rels_xml(sheet_count: usize) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
"#,
    );
    for i in 1..=sheet_count {
        s.push_str(&format!(
            "  <Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{}.xml\"/>\n",
            i, i
        ));
    }
    let styles_rid = sheet_count + 1;
    s.push_str(&format!(
        "  <Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\n",
        styles_rid
    ));
    s.push_str("</Relationships>");
    s
}

fn build_styles_xml() -> &'static str {
    // Style 0: default
    // Style 1: header (bold font + #EEF2F7 fill + thin border)
    // Style 2: text format (built-in numFmtId="49", `@`) so long bank accounts never turn into scientific notation
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font>
      <sz val="11"/>
      <name val="Microsoft YaHei"/>
    </font>
    <font>
      <b/>
      <sz val="11"/>
      <name val="Microsoft YaHei"/>
    </font>
  </fonts>
  <fills count="3">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
    <fill>
      <patternFill patternType="solid">
        <fgColor rgb="FFEEF2F7"/>
        <bgColor indexed="64"/>
      </patternFill>
    </fill>
  </fills>
  <borders count="2">
    <border><left/><right/><top/><bottom/><diagonal/></border>
    <border>
      <left style="thin"><color rgb="FFD0D7E2"/></left>
      <right style="thin"><color rgb="FFD0D7E2"/></right>
      <top style="thin"><color rgb="FFD0D7E2"/></top>
      <bottom style="thin"><color rgb="FFD0D7E2"/></bottom>
      <diagonal/>
    </border>
  </borders>
  <cellStyleXfs count="1">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
  </cellStyleXfs>
  <cellXfs count="3">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1">
      <alignment vertical="center"/>
    </xf>
    <xf numFmtId="49" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
  </cellXfs>
  <cellStyles count="1">
    <cellStyle name="Normal" xfId="0" builtinId="0"/>
  </cellStyles>
</styleSheet>"#
}

fn build_worksheet_xml(sheet: &SheetSpec) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
"#,
    );

    if !sheet.col_widths.is_empty() {
        s.push_str("  <cols>\n");
        for (i, w) in sheet.col_widths.iter().enumerate() {
            let col_num = i + 1;
            if sheet.text_cols.contains(&col_num) {
                s.push_str(&format!(
                    "    <col min=\"{}\" max=\"{}\" width=\"{:.1}\" style=\"2\" customWidth=\"1\"/>\n",
                    col_num, col_num, w
                ));
            } else {
                s.push_str(&format!(
                    "    <col min=\"{}\" max=\"{}\" width=\"{:.1}\" customWidth=\"1\"/>\n",
                    col_num, col_num, w
                ));
            }
        }
        s.push_str("  </cols>\n");
    }

    s.push_str("  <sheetData>\n");

    // Header row (row 1)
    if !sheet.headers.is_empty() {
        s.push_str("    <row r=\"1\">\n");
        for (c_idx, h) in sheet.headers.iter().enumerate() {
            let cref = format!("{}1", col_index_to_letters(c_idx));
            s.push_str(&format!(
                "      <c r=\"{}\" t=\"inlineStr\" s=\"1\"><is><t xml:space=\"preserve\">{}</t></is></c>\n",
                cref,
                xml_escape(h)
            ));
        }
        s.push_str("    </row>\n");
    }

    // Data rows (row 2+)
    for (r_offset, row) in sheet.rows.iter().enumerate() {
        let r_num = r_offset + 2;
        s.push_str(&format!("    <row r=\"{}\">\n", r_num));
        for (c_idx, val) in row.iter().enumerate() {
            let cref = format!("{}{}", col_index_to_letters(c_idx), r_num);
            let style = if sheet.text_cols.contains(&(c_idx + 1)) {
                2
            } else {
                sheet.data_style
            };
            s.push_str(&format!(
                "      <c r=\"{}\" t=\"inlineStr\" s=\"{}\"><is><t xml:space=\"preserve\">{}</t></is></c>\n",
                cref,
                style,
                xml_escape(val)
            ));
        }
        s.push_str("    </row>\n");
    }

    s.push_str("  </sheetData>\n</worksheet>");
    s
}

fn write_xlsx(path: &Path, sheets: &[SheetSpec]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;
        }
    }
    let file = File::create(path).map_err(|e| format!("无法创建 Excel 文件: {}", e))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut write_entry = |name: &str, content: &str| -> Result<(), String> {
        zip.start_file(name, opts)
            .map_err(|e| format!("写入 {} 失败: {}", name, e))?;
        zip.write_all(content.as_bytes())
            .map_err(|e| format!("写入 {} 内容失败: {}", name, e))?;
        Ok(())
    };

    write_entry("[Content_Types].xml", &build_content_types_xml(sheets.len()))?;
    write_entry("_rels/.rels", build_root_rels_xml())?;
    write_entry("xl/workbook.xml", &build_workbook_xml(sheets))?;
    write_entry("xl/_rels/workbook.xml.rels", &build_workbook_rels_xml(sheets.len()))?;
    write_entry("xl/styles.xml", build_styles_xml())?;

    for (idx, sheet) in sheets.iter().enumerate() {
        let target = format!("xl/worksheets/sheet{}.xml", idx + 1);
        write_entry(&target, &build_worksheet_xml(sheet))?;
    }

    zip.finish()
        .map_err(|e| format!("完成 Excel 写入失败: {}", e))?;
    Ok(())
}

pub fn export_mapping_template_xlsx(path: &Path) -> Result<(), String> {
    let sheets = vec![
        SheetSpec {
            name: "公司映射".to_string(),
            headers: vec![
                "序号".into(),
                "公司名称".into(),
                "公司简称".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: vec![
                vec![
                    "1".into(),
                    "示例-某某控股有限公司".into(),
                    "某某控股/某某集团".into(),
                    "A-控".into(),
                    "示例行，导入前请替换或删除；多个简称用 / 分隔".into(),
                ],
                vec![
                    "2".into(),
                    "示例-星辰科技有限公司".into(),
                    "星辰科技".into(),
                    "B-星".into(),
                    "示例行，导入前请替换或删除".into(),
                ],
            ],
            col_widths: vec![8.0, 34.0, 26.0, 14.0, 34.0],
            data_style: 0,
            text_cols: vec![],
        },
        SheetSpec {
            name: "银行账户".to_string(),
            headers: vec![
                "序号".into(),
                "银行账号".into(),
                "开户行".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: vec![
                vec![
                    "1".into(),
                    "6222020000000000001".into(),
                    "示例银行深圳支行".into(),
                    "YH-01".into(),
                    "示例行，银行账号列已设为文本格式，防止变成科学计数法".into(),
                ],
                vec![
                    "2".into(),
                    "6214830000000000002".into(),
                    "示例商业银行上海分行".into(),
                    "YH-02".into(),
                    "示例行，导入前请替换或删除".into(),
                ],
            ],
            col_widths: vec![8.0, 28.0, 28.0, 14.0, 34.0],
            data_style: 2,
            text_cols: vec![1, 2, 3, 4, 5],
        },
        SheetSpec {
            name: "其他信息".to_string(),
            headers: vec![
                "序号".into(),
                "内容".into(),
                "类型".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: vec![
                vec![
                    "1".into(),
                    "示例市高新区某路88号".into(),
                    "地址".into(),
                    "DZ-01".into(),
                    "示例行，导入前请替换或删除".into(),
                ],
                vec![
                    "2".into(),
                    "PRJ-2026-DEMO".into(),
                    "项目编号".into(),
                    "XM-01".into(),
                    "示例行，导入前请替换或删除".into(),
                ],
            ],
            col_widths: vec![8.0, 34.0, 16.0, 14.0, 34.0],
            data_style: 2,
            text_cols: vec![2],
        },
        SheetSpec {
            name: "填写说明".to_string(),
            headers: vec!["项目".into(), "说明".into()],
            rows: vec![
                vec![
                    "1. 表头要求".into(),
                    "请勿修改第一行标准表头名称；系统依据表头自动识别「公司映射」「银行账户」「其他信息」。".into(),
                ],
                vec![
                    "2. 公司简称写法".into(),
                    "同一公司如有多个简称或别名，请使用英文斜杠 / 分隔，例如：某某控股/某某集团。".into(),
                ],
                vec![
                    "3. 示例行处理".into(),
                    "模板中的示例数据仅供演示，正式使用前请替换或删除示例行，以免误导入。".into(),
                ],
                vec![
                    "4. 银行账号格式".into(),
                    "「银行账户」工作表已预设为文本格式（@），直接填写 16~25 位长账号不会被 Excel 转为科学计数法。".into(),
                ],
                vec![
                    "5. 必填字段".into(),
                    "每条映射至少需填写主体字段（公司名称或简称 / 银行账号 / 内容）与「代号」，缺少关键字段的行会在导入时跳过并提示。".into(),
                ],
                vec![
                    "6. 导入方式".into(),
                    "保存本文件后，打开脱敏工具，进入「规则管理 → 公司映射表 → 导入表格」选择本文件即可导入（支持覆盖或追加合并）。".into(),
                ],
                vec![
                    "7. 本说明页".into(),
                    "导入时系统会自动忽略「填写说明」工作表，无需手动删除。".into(),
                ],
            ],
            col_widths: vec![18.0, 78.0],
            data_style: 0,
            text_cols: vec![],
        },
    ];
    write_xlsx(path, &sheets)
}

pub fn export_mapping_xlsx(path: &Path, tables: &Tables) -> Result<(), String> {
    let company_rows: Vec<Vec<String>> = tables
        .rows
        .iter()
        .map(|r| {
            vec![
                r.seq.clone(),
                r.full.clone(),
                r.short.clone(),
                r.code.clone(),
                r.note.clone(),
            ]
        })
        .collect();
    let bank_rows: Vec<Vec<String>> = tables
        .banks
        .iter()
        .map(|b| {
            vec![
                b.seq.clone(),
                b.account.clone(),
                b.bank.clone(),
                b.code.clone(),
                b.note.clone(),
            ]
        })
        .collect();
    let other_rows: Vec<Vec<String>> = tables
        .others
        .iter()
        .map(|o| {
            vec![
                o.seq.clone(),
                o.text.clone(),
                o.kind.clone(),
                o.code.clone(),
                o.note.clone(),
            ]
        })
        .collect();

    let sheets = vec![
        SheetSpec {
            name: "公司映射".to_string(),
            headers: vec![
                "序号".into(),
                "公司名称".into(),
                "公司简称".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: company_rows,
            col_widths: vec![8.0, 34.0, 26.0, 14.0, 26.0],
            data_style: 0,
            text_cols: vec![],
        },
        SheetSpec {
            name: "银行账户".to_string(),
            headers: vec![
                "序号".into(),
                "银行账号".into(),
                "开户行".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: bank_rows,
            col_widths: vec![8.0, 28.0, 28.0, 14.0, 26.0],
            data_style: 2,
            text_cols: vec![1, 2, 3, 4, 5],
        },
        SheetSpec {
            name: "其他信息".to_string(),
            headers: vec![
                "序号".into(),
                "内容".into(),
                "类型".into(),
                "代号".into(),
                "备注".into(),
            ],
            rows: other_rows,
            col_widths: vec![8.0, 34.0, 16.0, 14.0, 26.0],
            data_style: 2,
            text_cols: vec![2],
        },
    ];
    write_xlsx(path, &sheets)
}

// ============================================================================
// Unified Importer (XLSX / CSV / JSON)
// ============================================================================

fn norm_zip_path(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_string()
}

fn attr_val(e: &BytesStart, key: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == key {
            return a.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    None
}

fn attr_val_local(e: &BytesStart, local: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        let k = a.key.as_ref();
        if k == local || k.ends_with(&[b':'].into_iter().chain(local.iter().copied()).collect::<Vec<u8>>()) {
            return a.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    None
}

fn resolve_xl_target(target: &str) -> String {
    let cleaned = target.replace('\\', "/");
    if let Some(stripped) = cleaned.strip_prefix('/') {
        stripped.to_lowercase()
    } else if let Some(stripped) = cleaned.strip_prefix("../") {
        stripped.to_lowercase()
    } else if cleaned.to_lowercase().starts_with("xl/") {
        cleaned.to_lowercase()
    } else {
        format!("xl/{}", cleaned).to_lowercase()
    }
}

fn parse_workbook_rels(xml: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let local = name.local_name();
                if local.as_ref() == b"Relationship" {
                    if let (Some(id), Some(target)) = (attr_val(e, b"Id"), attr_val(e, b"Target")) {
                        map.insert(id, resolve_xl_target(&target));
                    }
                }
            }
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn parse_workbook_sheets(xml: &[u8], rels: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut sheets = Vec::new();
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let local = name.local_name();
                if local.as_ref() == b"sheet" {
                    let sheet_name = attr_val(e, b"name").unwrap_or_default();
                    let rid = attr_val(e, b"r:id").or_else(|| attr_val_local(e, b"id"));
                    if let Some(rid) = rid {
                        if let Some(target) = rels.get(&rid) {
                            sheets.push((sheet_name, target.clone()));
                        }
                    }
                }
            }
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    sheets
}

fn parse_shared_strings(xml: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut list = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut in_rph = false;
    let mut cur = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) => match e.name().local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    in_rph = false;
                    cur.clear();
                }
                b"rPh" if in_si => in_rph = true,
                b"t" if in_si && !in_rph => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                if e.name().local_name().as_ref() == b"si" {
                    list.push(String::new());
                }
            }
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                b"si" => {
                    list.push(cur.clone());
                    in_si = false;
                    in_t = false;
                    in_rph = false;
                }
                b"rPh" => in_rph = false,
                b"t" => in_t = false,
                _ => {}
            },
            Ok(Event::Text(ref t)) if in_si && in_t && !in_rph => {
                cur.push_str(&t.unescape().map_err(|e| format!("解析 sharedStrings 失败: {}", e))?);
            }
            Ok(Event::CData(ref c)) if in_si && in_t && !in_rph => {
                cur.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            Err(e) => return Err(format!("解析 sharedStrings 失败: {}", e)),
            _ => {}
        }
        buf.clear();
    }
    Ok(list)
}

fn parse_worksheet_rows(
    xml: &[u8],
    shared_strings: &[String],
) -> Result<Vec<(usize, Vec<String>)>, String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut rows: Vec<(usize, Vec<String>)> = Vec::new();

    let mut in_row = false;
    let mut cur_row_num = 0usize;
    let mut cur_row: Vec<String> = Vec::new();
    let mut next_col_idx = 0usize;

    let mut in_cell = false;
    let mut cell_col_idx = 0usize;
    let mut cell_type = String::new();
    let mut cell_val = String::new();
    let mut in_v = false;
    let mut in_t = false;
    let mut in_rph = false;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) => match e.name().local_name().as_ref() {
                b"row" => {
                    in_row = true;
                    cur_row.clear();
                    next_col_idx = 0;
                    cur_row_num = attr_val(e, b"r")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(cur_row_num + 1);
                }
                b"c" if in_row => {
                    in_cell = true;
                    cell_type = attr_val(e, b"t").unwrap_or_default();
                    let cref = attr_val(e, b"r").unwrap_or_default();
                    let (col_opt, _) = parse_cell_ref(&cref);
                    cell_col_idx = col_opt.unwrap_or(next_col_idx);
                    next_col_idx = cell_col_idx + 1;
                    cell_val.clear();
                    in_v = false;
                    in_t = false;
                    in_rph = false;
                }
                b"rPh" if in_cell => in_rph = true,
                b"v" if in_cell => in_v = true,
                b"t" if in_cell && !in_rph => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.name().local_name().as_ref() {
                b"c" if in_row => {
                    let cref = attr_val(e, b"r").unwrap_or_default();
                    let (col_opt, _) = parse_cell_ref(&cref);
                    let idx = col_opt.unwrap_or(next_col_idx);
                    next_col_idx = idx + 1;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                b"row" if in_row => {
                    rows.push((cur_row_num, std::mem::take(&mut cur_row)));
                    in_row = false;
                }
                b"c" if in_cell => {
                    let resolved = if cell_type == "s" {
                        cell_val
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| shared_strings.get(i).cloned())
                            .unwrap_or_default()
                    } else {
                        cell_val.clone()
                    };
                    let trimmed = resolved.trim().to_string();
                    if cell_col_idx >= cur_row.len() {
                        cur_row.resize(cell_col_idx + 1, String::new());
                    }
                    cur_row[cell_col_idx] = trimmed;
                    in_cell = false;
                    in_v = false;
                    in_t = false;
                    in_rph = false;
                }
                b"rPh" => in_rph = false,
                b"v" => in_v = false,
                b"t" => in_t = false,
                _ => {}
            },
            Ok(Event::Text(ref t)) if in_cell && (in_v || (in_t && !in_rph)) => {
                if let Ok(u) = t.unescape() {
                    cell_val.push_str(&u);
                }
            }
            Ok(Event::CData(ref c)) if in_cell && (in_v || (in_t && !in_rph)) => {
                cell_val.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            Err(e) => return Err(format!("解析工作表 XML 失败: {}", e)),
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableKind {
    Company,
    Bank,
    Other,
}

#[derive(Debug, Clone, Default)]
struct HeaderMap {
    kind: Option<TableKind>,
    seq: Option<usize>,
    full: Option<usize>,
    short: Option<usize>,
    account: Option<usize>,
    bank: Option<usize>,
    text: Option<usize>,
    other_kind: Option<usize>,
    category_route: Option<usize>,
    code: Option<usize>,
    note: Option<usize>,
}

fn norm_header(s: &str) -> String {
    s.trim()
        .trim_start_matches('\u{FEFF}')
        .to_lowercase()
}

fn match_header(headers: &[String], allow_category_routing: bool) -> HeaderMap {
    let mut hm = HeaderMap::default();
    for (idx, raw) in headers.iter().enumerate() {
        let h = norm_header(raw);
        if h.is_empty() {
            continue;
        }
        match h.as_str() {
            "序号" | "编号" | "seq" | "no" | "no." => {
                hm.seq.get_or_insert(idx);
            }
            "公司名称" | "公司全称" | "全称" | "公司" | "企业名称" | "full" | "company" => {
                hm.full.get_or_insert(idx);
            }
            "公司简称" | "简称" | "别名" | "short" | "alias" => {
                hm.short.get_or_insert(idx);
            }
            "银行账号" | "账号" | "卡号" | "银行卡号" | "账户" | "account" => {
                hm.account.get_or_insert(idx);
            }
            "开户行" | "开户银行" | "银行" | "银行名称" | "bank" => {
                hm.bank.get_or_insert(idx);
            }
            "内容" | "原文" | "敏感内容" | "关键词" | "敏感词" | "text" | "content" => {
                hm.text.get_or_insert(idx);
            }
            "类型" | "类别" | "kind" | "type" => {
                hm.other_kind.get_or_insert(idx);
            }
            "分类" => {
                hm.other_kind.get_or_insert(idx);
                if allow_category_routing {
                    hm.category_route.get_or_insert(idx);
                }
            }
            "表类型" | "category" | "table" => {
                if allow_category_routing {
                    hm.category_route.get_or_insert(idx);
                }
            }
            "代号" | "脱敏代号" | "替换代号" | "code" => {
                hm.code.get_or_insert(idx);
            }
            "备注" | "说明" | "note" | "remark" => {
                hm.note.get_or_insert(idx);
            }
            _ => {}
        }
    }

    if hm.full.is_some() || (hm.short.is_some() && hm.account.is_none() && hm.text.is_none()) {
        hm.kind = Some(TableKind::Company);
    } else if hm.account.is_some() {
        hm.kind = Some(TableKind::Bank);
    } else if hm.text.is_some() {
        hm.kind = Some(TableKind::Other);
    }
    hm
}

fn cell_at(row: &[String], col: Option<usize>) -> String {
    col.and_then(|i| row.get(i))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

struct WarningCollector {
    items: Vec<String>,
    suppressed: usize,
}

impl WarningCollector {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            suppressed: 0,
        }
    }

    fn push_detail(&mut self, msg: String) {
        if self.items.len() < MAX_DETAILED_WARNINGS {
            self.items.push(msg);
        } else {
            self.suppressed += 1;
        }
    }

    fn push_always(&mut self, msg: String) {
        self.items.push(msg);
    }

    fn finish(mut self) -> Vec<String> {
        if self.suppressed > 0 {
            self.items
                .push(format!("其余 {} 条类似警告已省略", self.suppressed));
        }
        self.items
    }
}

fn detect_category_override(val: &str) -> Option<TableKind> {
    match val.trim().to_lowercase().as_str() {
        "公司" | "公司映射" | "company" => Some(TableKind::Company),
        "银行" | "银行账户" | "银行账号" | "bank" => Some(TableKind::Bank),
        "其他" | "其他信息" | "other" => Some(TableKind::Other),
        _ => None,
    }
}

fn collect_existing_codes(tables: &Tables) -> HashSet<String> {
    let mut set = HashSet::new();
    for r in &tables.rows {
        let c = r.code.trim();
        if !c.is_empty() {
            set.insert(c.to_lowercase());
        }
    }
    for b in &tables.banks {
        let c = b.code.trim();
        if !c.is_empty() {
            set.insert(c.to_lowercase());
        }
    }
    for o in &tables.others {
        let c = o.code.trim();
        if !c.is_empty() {
            set.insert(c.to_lowercase());
        }
    }
    set
}

fn next_unique_code(prefix: &str, seq: &mut usize, used_codes: &mut HashSet<String>) -> String {
    loop {
        let cand = format!("{}{:03}", prefix, *seq);
        *seq += 1;
        if used_codes.insert(cand.to_lowercase()) {
            return cand;
        }
    }
}

fn fill_generated_codes(
    tables: &mut Tables,
    opts: &ImportOptions,
    existing: Option<&Tables>,
) -> (usize, Vec<GeneratedCodeSample>) {
    if !opts.auto_gen_code {
        return (0, Vec::new());
    }
    let mut used_codes = existing.map(collect_existing_codes).unwrap_or_default();
    used_codes.extend(collect_existing_codes(tables));

    let row_prefix = opts.prefix_for("rows");
    let bank_prefix = opts.prefix_for("banks");
    let other_prefix = opts.prefix_for("others");

    let mut row_seq = 1usize;
    let mut bank_seq = 1usize;
    let mut other_seq = 1usize;
    let mut generated_count = 0usize;
    let mut samples: Vec<GeneratedCodeSample> = Vec::new();

    for r in &mut tables.rows {
        if r.code.trim().is_empty() {
            let code = next_unique_code(&row_prefix, &mut row_seq, &mut used_codes);
            r.code = code.clone();
            generated_count += 1;
            if samples.len() < MAX_GENERATED_SAMPLES {
                let name = if !r.full.trim().is_empty() {
                    r.full.clone()
                } else {
                    r.short.clone()
                };
                samples.push(GeneratedCodeSample {
                    category: "公司映射".to_string(),
                    name,
                    code,
                });
            }
        }
    }

    for b in &mut tables.banks {
        if b.code.trim().is_empty() {
            let code = next_unique_code(&bank_prefix, &mut bank_seq, &mut used_codes);
            b.code = code.clone();
            generated_count += 1;
            if samples.len() < MAX_GENERATED_SAMPLES {
                samples.push(GeneratedCodeSample {
                    category: "银行账户".to_string(),
                    name: b.account.clone(),
                    code,
                });
            }
        }
    }

    for o in &mut tables.others {
        if o.code.trim().is_empty() {
            let code = next_unique_code(&other_prefix, &mut other_seq, &mut used_codes);
            o.code = code.clone();
            generated_count += 1;
            if samples.len() < MAX_GENERATED_SAMPLES {
                samples.push(GeneratedCodeSample {
                    category: "其他信息".to_string(),
                    name: o.text.clone(),
                    code,
                });
            }
        }
    }

    (generated_count, samples)
}

/// Processes parsed rows (with 1-based row numbers) from a single worksheet or CSV.
/// Returns `true` if a valid standard header was recognized.
fn ingest_rows(
    label: &str,
    rows: &[(usize, Vec<String>)],
    allow_category_routing: bool,
    auto_gen_code: bool,
    tables: &mut Tables,
    missing_code_count: &mut usize,
    warnings: &mut WarningCollector,
) -> bool {
    let first_non_empty = rows
        .iter()
        .enumerate()
        .find(|(_, (_, r))| r.iter().any(|c| !c.trim().is_empty()));
    let Some((header_pos, (_, header_cells))) = first_non_empty else {
        return false;
    };

    let hm = match_header(header_cells, allow_category_routing);
    let Some(default_kind) = hm.kind else {
        warnings.push_always(format!("工作表「{}」未识别到标准表头，已跳过", label));
        return false;
    };

    for (row_num, row) in &rows[(header_pos + 1)..] {
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let cat_val = cell_at(row, hm.category_route);
        let routed_kind = if allow_category_routing && hm.category_route.is_some() {
            detect_category_override(&cat_val).unwrap_or(default_kind)
        } else {
            default_kind
        };

        let seq = cell_at(row, hm.seq);
        let code = cell_at(row, hm.code);
        let note = cell_at(row, hm.note);

        match routed_kind {
            TableKind::Company => {
                let mut full = cell_at(row, hm.full);
                let short = cell_at(row, hm.short);
                if full.is_empty() && hm.full.is_none() {
                    full = cell_at(row, hm.text);
                }
                let has_primary = !full.is_empty() || !short.is_empty();
                if has_primary && !code.is_empty() {
                    tables.rows.push(CompanyRow {
                        seq,
                        full,
                        short,
                        code,
                        note,
                    });
                } else if has_primary && code.is_empty() {
                    *missing_code_count += 1;
                    if auto_gen_code {
                        tables.rows.push(CompanyRow {
                            seq,
                            full,
                            short,
                            code: String::new(),
                            note,
                        });
                    } else {
                        warnings.push_detail(format!(
                            "「{}」第 {} 行缺少代号，已跳过",
                            label, row_num
                        ));
                    }
                } else {
                    warnings.push_detail(format!(
                        "「{}」第 {} 行缺少公司名称或代号，已跳过",
                        label, row_num
                    ));
                }
            }
            TableKind::Bank => {
                let mut account = cell_at(row, hm.account);
                if account.is_empty() && hm.account.is_none() {
                    account = cell_at(row, hm.text);
                }
                let mut bank = cell_at(row, hm.bank);
                if bank.is_empty() && hm.bank.is_none() {
                    bank = cell_at(row, hm.short);
                }
                if !account.is_empty() && !code.is_empty() {
                    tables.banks.push(BankRow {
                        seq,
                        account,
                        bank,
                        code,
                        note,
                    });
                } else if !account.is_empty() && code.is_empty() {
                    *missing_code_count += 1;
                    if auto_gen_code {
                        tables.banks.push(BankRow {
                            seq,
                            account,
                            bank,
                            code: String::new(),
                            note,
                        });
                    } else {
                        warnings.push_detail(format!(
                            "「{}」第 {} 行缺少代号，已跳过",
                            label, row_num
                        ));
                    }
                } else {
                    warnings.push_detail(format!(
                        "「{}」第 {} 行缺少银行账号或代号，已跳过",
                        label, row_num
                    ));
                }
            }
            TableKind::Other => {
                let mut text = cell_at(row, hm.text);
                if text.is_empty() && hm.text.is_none() {
                    text = cell_at(row, hm.full);
                }
                let kind = if hm.other_kind.is_some() && hm.other_kind != hm.category_route {
                    cell_at(row, hm.other_kind)
                } else if detect_category_override(&cat_val).is_some() {
                    String::new()
                } else {
                    cell_at(row, hm.other_kind)
                };
                if !text.is_empty() && !code.is_empty() {
                    tables.others.push(OtherRow {
                        seq,
                        text,
                        kind,
                        code,
                        note,
                    });
                } else if !text.is_empty() && code.is_empty() {
                    *missing_code_count += 1;
                    if auto_gen_code {
                        tables.others.push(OtherRow {
                            seq,
                            text,
                            kind,
                            code: String::new(),
                            note,
                        });
                    } else {
                        warnings.push_detail(format!(
                            "「{}」第 {} 行缺少代号，已跳过",
                            label, row_num
                        ));
                    }
                } else {
                    warnings.push_detail(format!(
                        "「{}」第 {} 行缺少内容或代号，已跳过",
                        label, row_num
                    ));
                }
            }
        }
    }

    true
}

fn import_xlsx(
    path: &Path,
    opts: &ImportOptions,
    existing: Option<&Tables>,
) -> Result<ImportOutcome, String> {
    let f = File::open(path).map_err(|e| format!("无法打开 Excel 文件: {}", e))?;
    let mut archive =
        ZipArchive::new(f).map_err(|e| format!("无法解析 Excel 文件（非有效 xlsx）: {}", e))?;

    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 xlsx 条目失败: {}", e))?;
        if entry.is_dir() {
            continue;
        }
        let key = norm_zip_path(entry.name()).to_lowercase();
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("读取 xlsx 内容失败: {}", e))?;
        entries.insert(key, data);
    }

    let shared_strings = entries
        .get("xl/sharedstrings.xml")
        .map(|xml| parse_shared_strings(xml))
        .transpose()?
        .unwrap_or_default();

    let mut sheet_targets: Vec<(String, String)> = Vec::new();
    if let (Some(wb_xml), Some(rels_xml)) = (
        entries.get("xl/workbook.xml"),
        entries.get("xl/_rels/workbook.xml.rels"),
    ) {
        let rels = parse_workbook_rels(rels_xml);
        for (name, target) in parse_workbook_sheets(wb_xml, &rels) {
            if entries.contains_key(&target) {
                sheet_targets.push((name, target));
            }
        }
    }

    if sheet_targets.is_empty() {
        let mut fallback: Vec<String> = entries
            .keys()
            .filter(|k| k.starts_with("xl/worksheets/sheet") && k.ends_with(".xml"))
            .cloned()
            .collect();
        fallback.sort();
        for target in fallback {
            let label = target
                .rsplit('/')
                .next()
                .unwrap_or(&target)
                .trim_end_matches(".xml")
                .to_string();
            sheet_targets.push((label, target));
        }
    }

    let mut tables = Tables::default();
    let mut warnings = WarningCollector::new();
    let mut missing_code_count = 0usize;
    let mut valid_tables = 0usize;

    for (sheet_name, target) in sheet_targets {
        if sheet_name.contains("说明") || sheet_name.to_lowercase().contains("readme") {
            continue;
        }
        let Some(xml) = entries.get(&target) else {
            continue;
        };
        let rows = parse_worksheet_rows(xml, &shared_strings)?;
        if ingest_rows(
            &sheet_name,
            &rows,
            false,
            opts.auto_gen_code,
            &mut tables,
            &mut missing_code_count,
            &mut warnings,
        ) {
            valid_tables += 1;
        }
    }

    let (generated_count, generated_samples) = fill_generated_codes(&mut tables, opts, existing);

    let total_rows = tables.rows.len() + tables.banks.len() + tables.others.len();
    if total_rows == 0 && missing_code_count == 0 && valid_tables == 0 {
        return Err(
            "未在文件中识别到有效的映射数据，建议先点击「下载 Excel 模板」查看标准表头"
                .to_string(),
        );
    }

    Ok(ImportOutcome {
        tables,
        pan_alias_code: HashMap::new(),
        warnings: warnings.finish(),
        source_kind: "xlsx".to_string(),
        missing_code_count,
        generated_count,
        generated_samples,
    })
}

fn parse_csv_rfc4180(input: &str) -> Vec<(usize, Vec<String>)> {
    let mut rows: Vec<(usize, Vec<String>)> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_field = String::new();
    let mut in_quotes = false;
    let mut line_num = 1usize;
    let mut row_start_line = 1usize;

    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                if ch == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    line_num += 1;
                    cur_field.push('\n');
                } else {
                    if ch == '\n' {
                        line_num += 1;
                    }
                    cur_field.push(ch);
                }
            }
        } else {
            match ch {
                '"' if cur_field.is_empty() => {
                    in_quotes = true;
                }
                ',' => {
                    cur_row.push(cur_field.trim().to_string());
                    cur_field.clear();
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    cur_row.push(cur_field.trim().to_string());
                    cur_field.clear();
                    rows.push((row_start_line, std::mem::take(&mut cur_row)));
                    line_num += 1;
                    row_start_line = line_num;
                }
                '\n' => {
                    cur_row.push(cur_field.trim().to_string());
                    cur_field.clear();
                    rows.push((row_start_line, std::mem::take(&mut cur_row)));
                    line_num += 1;
                    row_start_line = line_num;
                }
                _ => cur_field.push(ch),
            }
        }
    }

    if !cur_field.is_empty() || !cur_row.is_empty() {
        cur_row.push(cur_field.trim().to_string());
        rows.push((row_start_line, cur_row));
    }

    rows
}

fn import_csv(
    path: &Path,
    opts: &ImportOptions,
    existing: Option<&Tables>,
) -> Result<ImportOutcome, String> {
    let bytes = fs::read(path).map_err(|e| format!("无法读取 CSV 文件: {}", e))?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.trim_start_matches('\u{FEFF}').to_string(),
        Err(_) => {
            let (decoded, _, _) = encoding_rs::GB18030.decode(&bytes);
            decoded.trim_start_matches('\u{FEFF}').to_string()
        }
    };

    let rows = parse_csv_rfc4180(&text);
    let label = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("CSV");

    let mut tables = Tables::default();
    let mut warnings = WarningCollector::new();
    let mut missing_code_count = 0usize;
    let matched = ingest_rows(
        label,
        &rows,
        true,
        opts.auto_gen_code,
        &mut tables,
        &mut missing_code_count,
        &mut warnings,
    );

    let (generated_count, generated_samples) = fill_generated_codes(&mut tables, opts, existing);

    let total_rows = tables.rows.len() + tables.banks.len() + tables.others.len();
    if total_rows == 0 && missing_code_count == 0 && !matched {
        return Err(
            "未在文件中识别到有效的映射数据，建议先点击「下载 Excel 模板」查看标准表头"
                .to_string(),
        );
    }

    Ok(ImportOutcome {
        tables,
        pan_alias_code: HashMap::new(),
        warnings: warnings.finish(),
        source_kind: "csv".to_string(),
        missing_code_count,
        generated_count,
        generated_samples,
    })
}

pub fn import_mapping_file_with_options(
    path: &Path,
    opts: &ImportOptions,
    existing: Option<&Tables>,
) -> Result<ImportOutcome, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "json" => {
            let mut cfg = load_config(path)?;
            let mut missing_code_count = 0usize;
            for r in &cfg.tables.rows {
                if (!r.full.trim().is_empty() || !r.short.trim().is_empty())
                    && r.code.trim().is_empty()
                {
                    missing_code_count += 1;
                }
            }
            for b in &cfg.tables.banks {
                if !b.account.trim().is_empty() && b.code.trim().is_empty() {
                    missing_code_count += 1;
                }
            }
            for o in &cfg.tables.others {
                if !o.text.trim().is_empty() && o.code.trim().is_empty() {
                    missing_code_count += 1;
                }
            }
            let (generated_count, generated_samples) =
                fill_generated_codes(&mut cfg.tables, opts, existing);
            Ok(ImportOutcome {
                tables: cfg.tables,
                pan_alias_code: cfg.pan_alias_code,
                warnings: Vec::new(),
                source_kind: "json".to_string(),
                missing_code_count,
                generated_count,
                generated_samples,
            })
        }
        "xlsx" => import_xlsx(path, opts, existing),
        "csv" => import_csv(path, opts, existing),
        _ => Err("不支持的文件格式，请选择 .xlsx、.csv 或 .json 文件".to_string()),
    }
}

pub fn import_mapping_file(path: &Path) -> Result<ImportOutcome, String> {
    let outcome = import_mapping_file_with_options(path, &ImportOptions::default(), None)?;
    let total = outcome.tables.rows.len() + outcome.tables.banks.len() + outcome.tables.others.len();
    if outcome.source_kind != "json" && total == 0 && outcome.missing_code_count == 0 {
        return Err(
            "未在文件中识别到有效的映射数据，建议先点击「下载 Excel 模板」查看标准表头"
                .to_string(),
        );
    }
    Ok(outcome)
}

// ============================================================================
// Conflict Detection
// ============================================================================

fn company_aliases(r: &CompanyRow) -> Vec<String> {
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    let full = r.full.trim();
    if !full.is_empty() && seen.insert(full.to_lowercase()) {
        keys.push(full.to_string());
    }
    for part in r.short.split('/') {
        let s = part.trim();
        if !s.is_empty() && seen.insert(s.to_lowercase()) {
            keys.push(s.to_string());
        }
    }
    keys
}

pub fn detect_conflicts(
    existing: &Tables,
    incoming: &Tables,
    mode: &str,
) -> Vec<MappingConflict> {
    let mut conflicts: Vec<MappingConflict> = Vec::new();
    let mut seen_conflicts: HashSet<(String, String, String, String)> = HashSet::new();

    let mut push_conflict = |category: &str,
                             key: String,
                             existing_code: String,
                             incoming_code: String,
                             source: &str| {
        let dedup = (
            category.to_string(),
            key.to_lowercase(),
            existing_code.clone(),
            incoming_code.clone(),
        );
        if seen_conflicts.insert(dedup) {
            conflicts.push(MappingConflict {
                category: category.to_string(),
                key,
                existing_code,
                incoming_code,
                source: source.to_string(),
            });
        }
    };

    // 1. Internal conflicts within incoming
    {
        let mut seen_company: HashMap<String, String> = HashMap::new();
        for r in &incoming.rows {
            let code = r.code.trim();
            if code.is_empty() {
                continue;
            }
            for k in company_aliases(r) {
                let kl = k.to_lowercase();
                if let Some(prev_code) = seen_company.get(&kl) {
                    if prev_code.to_lowercase() != code.to_lowercase() {
                        push_conflict(
                            "公司映射",
                            k,
                            prev_code.clone(),
                            code.to_string(),
                            "internal",
                        );
                    }
                } else {
                    seen_company.insert(kl, code.to_string());
                }
            }
        }

        let mut seen_bank: HashMap<String, String> = HashMap::new();
        for b in &incoming.banks {
            let acc = b.account.trim();
            let code = b.code.trim();
            if acc.is_empty() || code.is_empty() {
                continue;
            }
            let al = acc.to_lowercase();
            if let Some(prev_code) = seen_bank.get(&al) {
                if prev_code.to_lowercase() != code.to_lowercase() {
                    push_conflict(
                        "银行账户",
                        acc.to_string(),
                        prev_code.clone(),
                        code.to_string(),
                        "internal",
                    );
                }
            } else {
                seen_bank.insert(al, code.to_string());
            }
        }

        let mut seen_other: HashMap<String, String> = HashMap::new();
        for o in &incoming.others {
            let txt = o.text.trim();
            let code = o.code.trim();
            if txt.is_empty() || code.is_empty() {
                continue;
            }
            let tl = txt.to_lowercase();
            if let Some(prev_code) = seen_other.get(&tl) {
                if prev_code.to_lowercase() != code.to_lowercase() {
                    push_conflict(
                        "其他信息",
                        txt.to_string(),
                        prev_code.clone(),
                        code.to_string(),
                        "internal",
                    );
                }
            } else {
                seen_other.insert(tl, code.to_string());
            }
        }
    }

    // 2. Conflicts against existing table (only in append mode)
    if mode == "append" {
        let mut exist_company: HashMap<String, String> = HashMap::new();
        for r in &existing.rows {
            let code = r.code.trim();
            if code.is_empty() {
                continue;
            }
            for k in company_aliases(r) {
                exist_company.entry(k.to_lowercase()).or_insert_with(|| code.to_string());
            }
        }
        for r in &incoming.rows {
            let code = r.code.trim();
            if code.is_empty() {
                continue;
            }
            for k in company_aliases(r) {
                if let Some(ex_code) = exist_company.get(&k.to_lowercase()) {
                    if ex_code.to_lowercase() != code.to_lowercase() {
                        push_conflict(
                            "公司映射",
                            k,
                            ex_code.clone(),
                            code.to_string(),
                            "existing",
                        );
                    }
                }
            }
        }

        let mut exist_bank: HashMap<String, String> = HashMap::new();
        for b in &existing.banks {
            let acc = b.account.trim();
            let code = b.code.trim();
            if !acc.is_empty() && !code.is_empty() {
                exist_bank
                    .entry(acc.to_lowercase())
                    .or_insert_with(|| code.to_string());
            }
        }
        for b in &incoming.banks {
            let acc = b.account.trim();
            let code = b.code.trim();
            if acc.is_empty() || code.is_empty() {
                continue;
            }
            if let Some(ex_code) = exist_bank.get(&acc.to_lowercase()) {
                if ex_code.to_lowercase() != code.to_lowercase() {
                    push_conflict(
                        "银行账户",
                        acc.to_string(),
                        ex_code.clone(),
                        code.to_string(),
                        "existing",
                    );
                }
            }
        }

        let mut exist_other: HashMap<String, String> = HashMap::new();
        for o in &existing.others {
            let txt = o.text.trim();
            let code = o.code.trim();
            if !txt.is_empty() && !code.is_empty() {
                exist_other
                    .entry(txt.to_lowercase())
                    .or_insert_with(|| code.to_string());
            }
        }
        for o in &incoming.others {
            let txt = o.text.trim();
            let code = o.code.trim();
            if txt.is_empty() || code.is_empty() {
                continue;
            }
            if let Some(ex_code) = exist_other.get(&txt.to_lowercase()) {
                if ex_code.to_lowercase() != code.to_lowercase() {
                    push_conflict(
                        "其他信息",
                        txt.to_string(),
                        ex_code.clone(),
                        code.to_string(),
                        "existing",
                    );
                }
            }
        }
    }

    conflicts
}

// ============================================================================
// Table Merge (replace / append with conflict policy)
// ============================================================================

fn next_seq_seed<I: Iterator<Item = usize>>(nums: I, len: usize) -> usize {
    nums.max().unwrap_or(0).max(len)
}

fn company_primary_key(r: &CompanyRow) -> String {
    let full = r.full.trim();
    if !full.is_empty() {
        full.to_lowercase()
    } else {
        r.short.trim().to_lowercase()
    }
}

pub fn merge_tables(existing: &Tables, incoming: Tables, mode: &str) -> (Tables, MergeStats) {
    merge_tables_with_policy(existing, incoming, mode, "keep_existing")
}

pub fn merge_tables_with_policy(
    existing: &Tables,
    incoming: Tables,
    mode: &str,
    conflict_policy: &str,
) -> (Tables, MergeStats) {
    if mode != "append" {
        let added = incoming.rows.len() + incoming.banks.len() + incoming.others.len();
        return (
            incoming,
            MergeStats {
                added,
                updated: 0,
                skipped_dups: 0,
            },
        );
    }

    let overwrite = conflict_policy == "overwrite";
    let mut out = existing.clone();
    let mut added = 0usize;
    let mut updated = 0usize;
    let mut skipped_dups = 0usize;

    // 1. Company rows
    let mut row_key_to_idx: HashMap<String, usize> = HashMap::new();
    for (idx, r) in out.rows.iter().enumerate() {
        let pk = company_primary_key(r);
        if !pk.is_empty() {
            row_key_to_idx.entry(pk).or_insert(idx);
        }
    }
    let mut next_row_seq = next_seq_seed(
        out.rows
            .iter()
            .filter_map(|r| r.seq.trim().parse::<usize>().ok()),
        out.rows.len(),
    );
    for mut r in incoming.rows {
        let pk = company_primary_key(&r);
        if !pk.is_empty() {
            if let Some(&idx) = row_key_to_idx.get(&pk) {
                let ex = &mut out.rows[idx];
                if ex.code.trim().to_lowercase() == r.code.trim().to_lowercase() {
                    skipped_dups += 1;
                } else if overwrite {
                    ex.code = r.code;
                    if ex.full.trim().is_empty() && !r.full.trim().is_empty() {
                        ex.full = r.full;
                    }
                    if ex.short.trim().is_empty() && !r.short.trim().is_empty() {
                        ex.short = r.short;
                    }
                    if ex.note.trim().is_empty() && !r.note.trim().is_empty() {
                        ex.note = r.note;
                    }
                    updated += 1;
                } else {
                    skipped_dups += 1;
                }
                continue;
            }
        }
        if r.seq.trim().is_empty() {
            next_row_seq += 1;
            r.seq = next_row_seq.to_string();
        } else if let Ok(n) = r.seq.trim().parse::<usize>() {
            next_row_seq = next_row_seq.max(n);
        }
        let new_idx = out.rows.len();
        out.rows.push(r);
        if !pk.is_empty() {
            row_key_to_idx.insert(pk, new_idx);
        }
        added += 1;
    }

    // 2. Bank rows
    let mut bank_key_to_idx: HashMap<String, usize> = HashMap::new();
    for (idx, b) in out.banks.iter().enumerate() {
        let pk = b.account.trim().to_lowercase();
        if !pk.is_empty() {
            bank_key_to_idx.entry(pk).or_insert(idx);
        }
    }
    let mut next_bank_seq = next_seq_seed(
        out.banks
            .iter()
            .filter_map(|b| b.seq.trim().parse::<usize>().ok()),
        out.banks.len(),
    );
    for mut b in incoming.banks {
        let pk = b.account.trim().to_lowercase();
        if !pk.is_empty() {
            if let Some(&idx) = bank_key_to_idx.get(&pk) {
                let ex = &mut out.banks[idx];
                if ex.code.trim().to_lowercase() == b.code.trim().to_lowercase() {
                    skipped_dups += 1;
                } else if overwrite {
                    ex.code = b.code;
                    if ex.bank.trim().is_empty() && !b.bank.trim().is_empty() {
                        ex.bank = b.bank;
                    }
                    if ex.note.trim().is_empty() && !b.note.trim().is_empty() {
                        ex.note = b.note;
                    }
                    updated += 1;
                } else {
                    skipped_dups += 1;
                }
                continue;
            }
        }
        if b.seq.trim().is_empty() {
            next_bank_seq += 1;
            b.seq = next_bank_seq.to_string();
        } else if let Ok(n) = b.seq.trim().parse::<usize>() {
            next_bank_seq = next_bank_seq.max(n);
        }
        let new_idx = out.banks.len();
        out.banks.push(b);
        if !pk.is_empty() {
            bank_key_to_idx.insert(pk, new_idx);
        }
        added += 1;
    }

    // 3. Other rows
    let mut other_key_to_idx: HashMap<String, usize> = HashMap::new();
    for (idx, o) in out.others.iter().enumerate() {
        let pk = o.text.trim().to_lowercase();
        if !pk.is_empty() {
            other_key_to_idx.entry(pk).or_insert(idx);
        }
    }
    let mut next_other_seq = next_seq_seed(
        out.others
            .iter()
            .filter_map(|o| o.seq.trim().parse::<usize>().ok()),
        out.others.len(),
    );
    for mut o in incoming.others {
        let pk = o.text.trim().to_lowercase();
        if !pk.is_empty() {
            if let Some(&idx) = other_key_to_idx.get(&pk) {
                let ex = &mut out.others[idx];
                if ex.code.trim().to_lowercase() == o.code.trim().to_lowercase() {
                    skipped_dups += 1;
                } else if overwrite {
                    ex.code = o.code;
                    if ex.kind.trim().is_empty() && !o.kind.trim().is_empty() {
                        ex.kind = o.kind;
                    }
                    if ex.note.trim().is_empty() && !o.note.trim().is_empty() {
                        ex.note = o.note;
                    }
                    updated += 1;
                } else {
                    skipped_dups += 1;
                }
                continue;
            }
        }
        if o.seq.trim().is_empty() {
            next_other_seq += 1;
            o.seq = next_other_seq.to_string();
        } else if let Ok(n) = o.seq.trim().parse::<usize>() {
            next_other_seq = next_other_seq.max(n);
        }
        let new_idx = out.others.len();
        out.others.push(o);
        if !pk.is_empty() {
            other_key_to_idx.insert(pk, new_idx);
        }
        added += 1;
    }

    (
        out,
        MergeStats {
            added,
            updated,
            skipped_dups,
        },
    )
}
