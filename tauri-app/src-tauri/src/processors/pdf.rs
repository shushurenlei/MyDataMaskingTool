use crate::engine::Engine;
use crate::processors::{ProcError, ProcessResult};
use mupdf::pdf::{PdfDocument, PdfWriteOptions};
use mupdf::shape::{Shape, TextOptions, TextboxOptions};
use mupdf::{CjkFontOrdering, Document, Font, FontHints, FontLoader, Point, Rect, TextPageFlags};
use std::path::Path;
use std::sync::{Once, OnceLock};

static SYSTEM_CJK_FONT: OnceLock<Option<Vec<u8>>> = OnceLock::new();
static FONT_LOADER_INIT: Once = Once::new();

struct SystemCjkFontLoader;

impl FontLoader for SystemCjkFontLoader {
    fn load_cjk_font(&self, _name: &str, _ordering: CjkFontOrdering, _serif: bool) -> Option<Font> {
        system_cjk_font().and_then(|bytes| Font::from_bytes("cjk", bytes).ok())
    }

    fn load_fallback_font(&self, _script: u32, _language: u32, _hints: FontHints) -> Option<Font> {
        system_cjk_font().and_then(|bytes| Font::from_bytes("cjk", bytes).ok())
    }
}

fn ensure_cjk_font_loader() {
    FONT_LOADER_INIT.call_once(|| {
        mupdf::set_font_loader(SystemCjkFontLoader);
    });
}

fn system_cjk_font() -> Option<&'static [u8]> {
    SYSTEM_CJK_FONT
        .get_or_init(|| {
            let candidates = [
                // macOS
                "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
                "/Library/Fonts/Arial Unicode.ttf",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "/System/Library/Fonts/PingFang.ttc",
                // Windows
                "C:\\Windows\\Fonts\\simhei.ttf",
                "C:\\Windows\\Fonts\\msyh.ttc",
                "C:\\Windows\\Fonts\\simsun.ttc",
                // Linux fallback
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            ];
            for p in candidates {
                if let Ok(bytes) = std::fs::read(p) {
                    return Some(bytes);
                }
            }
            None
        })
        .as_deref()
}

struct LinePlan {
    rect: Rect,
    text: String,
    fontsize: f32,
    hits: usize,
    whole_block: bool,
}

pub fn process(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    ensure_cjk_font_loader();
    let src_s = src.to_string_lossy();
    let dst_s = dst.to_string_lossy();

    let gdoc = Document::open(src_s.as_ref())
        .map_err(|e| ProcError::Fail(format!("无法解析 pdf: {}", e)))?;
    let page_count = gdoc
        .page_count()
        .map_err(|e| ProcError::Fail(format!("读取 pdf 页数失败: {}", e)))?;

    // 扫描件检测：所有页均无可编辑文本
    let mut has_any_text = false;
    let mut all_page_plans: Vec<Vec<LinePlan>> = Vec::with_capacity(page_count as usize);

    for pno in 0..page_count {
        let page = gdoc
            .load_page(pno)
            .map_err(|e| ProcError::Fail(format!("读取第 {} 页失败: {}", pno + 1, e)))?;
        let tp = page
            .to_text_page(TextPageFlags::empty())
            .map_err(|e| ProcError::Fail(format!("提取第 {} 页文本失败: {}", pno + 1, e)))?;
        let raw_txt = tp.to_text().unwrap_or_default();
        if !raw_txt.trim().is_empty() {
            has_any_text = true;
        }

        let mut plans = Vec::new();
        for block in tp.blocks() {
            let mut blk_lines: Vec<(Rect, String, f32)> = Vec::new();
            for line in block.lines() {
                let mut ltext = String::new();
                let mut max_size = 10.5f32;
                let mut has_char = false;
                for ch in line.chars() {
                    if let Some(c) = ch.char() {
                        ltext.push(c);
                        if !has_char {
                            max_size = ch.size().clamp(6.0, 48.0);
                            has_char = true;
                        } else {
                            let s = ch.size();
                            if s > max_size && s <= 48.0 {
                                max_size = s;
                            }
                        }
                    }
                }
                if !ltext.trim().is_empty() {
                    blk_lines.push((line.bounds(), ltext, max_size));
                }
            }
            if blk_lines.is_empty() {
                continue;
            }
            let joined: String = blk_lines.iter().map(|(_, t, _)| t.as_str()).collect();
            let whole = engine.apply(&joined);
            if whole == joined {
                continue;
            }
            let per_line: String = blk_lines.iter().map(|(_, t, _)| engine.apply(t)).collect();
            if per_line == whole {
                // 按行处理（保留每行原位与字号，同行跨 span 已自动拼接）
                for (rect, ltext, fsize) in blk_lines {
                    let replaced = engine.apply(&ltext);
                    if replaced != ltext {
                        plans.push(LinePlan {
                            rect,
                            text: replaced,
                            fontsize: fsize,
                            hits: engine.hit_count(&ltext),
                            whole_block: false,
                        });
                    }
                }
            } else {
                // 跨行命中：整块擦除并重排
                let b_rect = block.bounds();
                let fsize = blk_lines
                    .iter()
                    .map(|(_, _, s)| *s)
                    .fold(10.5f32, f32::max);
                plans.push(LinePlan {
                    rect: b_rect,
                    text: whole,
                    fontsize: fsize,
                    hits: engine.hit_count(&joined),
                    whole_block: true,
                });
            }
        }
        all_page_plans.push(plans);
    }

    if !has_any_text {
        return Err(ProcError::Skip(
            "疑似扫描件 PDF（无可编辑文本），跳过".to_string(),
        ));
    }

    let mut pdoc = PdfDocument::open(src_s.as_ref())
        .map_err(|e| ProcError::Fail(format!("打开 PDF 写入失败: {}", e)))?;
    let font_bytes = system_cjk_font();
    let mut total_hits = 0usize;

    for (pno, plans) in all_page_plans.into_iter().enumerate() {
        if plans.is_empty() {
            continue;
        }
        let mut page = pdoc
            .load_pdf_page(pno as i32)
            .map_err(|e| ProcError::Fail(format!("加载第 {} 页失败: {}", pno + 1, e)))?;
        let page_box = page.media_box().unwrap_or(Rect::new(0.0, 0.0, 595.0, 842.0));

        for plan in &plans {
            page.add_redact_annotation(plan.rect)
                .map_err(|e| ProcError::Fail(format!("添加擦除区域失败: {}", e)))?;
        }
        page.apply_redactions()
            .map_err(|e| ProcError::Fail(format!("执行擦除失败: {}", e)))?;

        let mut shape =
            Shape::new(&mut page).map_err(|e| ProcError::Fail(format!("创建绘制层失败: {}", e)))?;

        for plan in plans {
            total_hits += plan.hits;
            if plan.whole_block {
                let mut tb_opts = TextboxOptions::default();
                tb_opts.fontsize = plan.fontsize;
                if let Some(bytes) = font_bytes {
                    tb_opts.fontname = "cjk".to_string();
                    tb_opts.fontfile = Some(bytes);
                }
                let mut r = plan.rect;
                r.y1 = (r.y1 + (r.y1 - r.y0).max(plan.fontsize * 2.0)).min(page_box.y1);
                r.x1 = r.x1.max(page_box.x1 - 12.0);
                shape
                    .insert_textbox(r, &plan.text, &tb_opts)
                    .map_err(|e| ProcError::Fail(format!("PDF 整块重绘失败: {}", e)))?;
            } else {
                let mut t_opts = TextOptions::default();
                t_opts.fontsize = plan.fontsize;
                if let Some(bytes) = font_bytes {
                    t_opts.fontname = "cjk".to_string();
                    t_opts.fontfile = Some(bytes);
                }
                let baseline_y = plan.rect.y1 - (plan.fontsize * 0.18);
                shape
                    .insert_text(Point::new(plan.rect.x0, baseline_y), &plan.text, &t_opts)
                    .map_err(|e| ProcError::Fail(format!("PDF 写入文本失败: {}", e)))?;
            }
        }
        shape
            .commit(&mut pdoc, true)
            .map_err(|e| ProcError::Fail(format!("提交 PDF 绘制失败: {}", e)))?;
    }

    let mut wopts = PdfWriteOptions::default();
    wopts.set_garbage(true);
    wopts.set_compress(true);
    pdoc.save_with_options(dst_s.as_ref(), wopts)
        .map_err(|e| ProcError::Fail(format!("保存 PDF 失败: {}", e)))?;

    Ok(ProcessResult {
        status: "ok".to_string(),
        hits: total_hits,
        reason: String::new(),
    })
}


/// 提取 PDF 全部页文本，供审阅与残留检查用。
pub fn extract_text(src: &Path) -> Result<String, String> {
    let gdoc = Document::open(src.to_string_lossy().as_ref())
        .map_err(|e| format!("无法解析 pdf: {}", e))?;
    let page_count = gdoc.page_count().map_err(|e| e.to_string())?;
    let mut out = String::new();
    for pno in 0..page_count {
        let page = gdoc.load_page(pno).map_err(|e| e.to_string())?;
        let tp = page
            .to_text_page(TextPageFlags::empty())
            .map_err(|e| e.to_string())?;
        if let Ok(t) = tp.to_text() {
            out.push_str(&t);
            out.push('\n');
        }
    }
    Ok(out)
}
