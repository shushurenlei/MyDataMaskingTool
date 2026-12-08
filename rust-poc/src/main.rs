use jieba_rs::Jieba;
use mupdf::pdf::PdfDocument;
use mupdf::shape::{Shape, TextOptions};
use mupdf::{Document, Point, Rect, TextPageFlags};

fn load_system_cjk_font() -> Option<Vec<u8>> {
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
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

pub fn redact_pdf_file(src: &str, dst: &str, target: &str, replacement: &str) -> Result<usize, mupdf::Error> {
    let quads = {
        let gdoc = Document::open(src)?;
        let gpage = gdoc.load_page(0)?;
        gpage.search(target, 64)?
    };
    let rects: Vec<Rect> = quads.into_iter().map(Rect::from).collect();
    if rects.is_empty() {
        return Ok(0);
    }

    let font_bytes = load_system_cjk_font();
    let mut opts = TextOptions::default();
    opts.fontsize = 12.0;
    if let Some(ref bytes) = font_bytes {
        opts.fontname = "cjk".to_string();
        opts.fontfile = Some(bytes);
    }

    let mut pdoc = PdfDocument::open(src)?;
    let mut page = pdoc.load_pdf_page(0)?;
    for r in &rects {
        page.add_redact_annotation(*r)?;
    }
    page.apply_redactions()?;

    let first_rect = rects[0];
    let mut shape = Shape::new(&mut page)?;
    shape
        .insert_text(Point::new(first_rect.x0, first_rect.y1 - 2.0), replacement, &opts)?
        .commit(&mut pdoc, true)?;
    pdoc.save(dst)?;
    Ok(rects.len())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let jieba = Jieba::new();
    let tags = jieba.tag("经办人王小明与李建国签字确认，人民币100元。", true);
    let names: Vec<&str> = tags
        .iter()
        .filter(|t| matches!(t.tag, "nr" | "nrfg" | "nrt"))
        .map(|t| t.word)
        .collect();
    println!("desensitize-poc ok | jieba-rs names: {:?}", names);

    if args.len() >= 5 {
        match redact_pdf_file(&args[1], &args[2], &args[3], &args[4]) {
            Ok(n) => println!("redacted {} occurrences -> {}", n, &args[2]),
            Err(e) => eprintln!("pdf error: {}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mupdf::Size;

    #[test]
    fn test_jieba_chinese_person_names() {
        let jieba = Jieba::new();
        let tags = jieba.tag("经办人王小明与李建国签字确认，人民币100元。", true);
        let names: Vec<&str> = tags
            .iter()
            .filter(|t| matches!(t.tag, "nr" | "nrfg" | "nrt"))
            .map(|t| t.word)
            .collect();
        assert!(names.contains(&"王小明"), "got: {:?}", names);
        assert!(names.contains(&"李建国"), "got: {:?}", names);
    }

    #[test]
    fn test_pdf_chinese_redact_and_replace() {
        let tmp = std::env::temp_dir();
        let src = tmp.join("rust_poc_in.pdf");
        let dst = tmp.join("rust_poc_out.pdf");
        let src_s = src.to_str().unwrap();
        let dst_s = dst.to_str().unwrap();

        let font_bytes = load_system_cjk_font().expect("system CJK font required");
        let mut opts = TextOptions::default();
        opts.fontname = "cjk".to_string();
        opts.fontfile = Some(&font_bytes);
        opts.fontsize = 12.0;

        {
            let mut doc = PdfDocument::new();
            let mut page = doc.new_page(Size::A4).expect("new_page");
            let mut shape = Shape::new(&mut page).expect("shape");
            shape
                .insert_text(
                    Point::new(50.0, 100.0),
                    "甲方：甲辰科技（深圳）有限公司",
                    &opts,
                )
                .expect("insert_text")
                .commit(&mut doc, true)
                .expect("commit");
            doc.save(src_s).expect("save src");
        }

        let n = redact_pdf_file(src_s, dst_s, "甲辰科技（深圳）有限公司", "A-深")
            .expect("redact_pdf_file");
        assert!(n >= 1);

        let out_doc = Document::open(dst_s).expect("open dst");
        let out_page = out_doc.load_page(0).expect("load dst page");
        let text = out_page
            .to_text_page(TextPageFlags::empty())
            .expect("to_text_page")
            .to_text()
            .expect("to_text");
        assert!(text.contains("A-深"), "replacement missing, got: {}", text);
        assert!(
            !text.contains("甲辰科技"),
            "sensitive text leaked in output PDF: {}",
            text
        );

        let _ = std::fs::remove_file(src);
        let _ = std::fs::remove_file(dst);
    }
}
