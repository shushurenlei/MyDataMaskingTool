use desensitize_tool_lib::batch::process_batch;
use desensitize_tool_lib::engine::Engine;
use desensitize_tool_lib::logger::Logger;
use desensitize_tool_lib::mapping::{rules_for_level, BankRow, CompanyRow, OtherRow, Rule, Tables};
use desensitize_tool_lib::ner::NameMasker;
use desensitize_tool_lib::processors;
use desensitize_tool_lib::reversible::{
    build_restore_engine, load_key_file, save_key_file, SensitiveMasker,
};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("desensitize_rust_test_{}", name));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_engine_long_first_case_insensitive_no_second_hit() {
    let eng = Engine::new(
        vec![
            Rule {
                alias: "甲辰科技（深圳）有限公司南山分公司".into(),
                code: "F-南山".into(),
            },
            Rule {
                alias: "甲辰科技".into(),
                code: "A-深".into(),
            },
            Rule {
                alias: "Zeta Pay Limited".into(),
                code: "C-港".into(),
            },
            Rule {
                alias: "ab".into(),
                code: "X".into(),
            },
            Rule {
                alias: "a".into(),
                code: "abX".into(),
            },
        ],
        None,
        None,
    );
    assert_eq!(eng.apply("甲辰科技（深圳）有限公司南山分公司"), "F-南山");
    assert_eq!(eng.apply("zeta pay limited 与 ZETA PAY LIMITED"), "C-港 与 C-港");
    assert_eq!(eng.apply("a"), "abX");
}

#[test]
fn test_levels_and_ner() {
    let tables = Tables {
        rows: vec![CompanyRow {
            full: "甲辰科技（深圳）有限公司".into(),
            short: "甲辰科技".into(),
            code: "A-深".into(),
            ..Default::default()
        }],
        banks: vec![BankRow {
            account: "6222021234567890123".into(),
            code: "YH-1".into(),
            ..Default::default()
        }],
        others: vec![OtherRow {
            text: "南山科技园88号".into(),
            code: "DZ-1".into(),
            ..Default::default()
        }],
    };
    let pan = HashMap::new();

    // 三级：仅公司主体
    let eng3 = Engine::new(rules_for_level(&tables, &pan, 3), None, None);
    let out3 = eng3.apply("甲辰科技 经办人王小明 6222021234567890123 南山科技园88号");
    assert!(out3.contains("A-深"));
    assert!(out3.contains("王小明"));
    assert!(out3.contains("6222021234567890123"));
    assert!(out3.contains("南山科技园88号"));

    // 二级：全量映射 + 自动人名
    let eng2 = Engine::new(
        rules_for_level(&tables, &pan, 2),
        None,
        Some(NameMasker::new(vec![])),
    );
    let out2 = eng2.apply("甲辰科技 经办人王小明 人民币100元 6222021234567890123 南山科技园88号");
    assert!(out2.contains("A-深"));
    assert!(out2.contains("YH-1"));
    assert!(out2.contains("DZ-1"));
    assert!(!out2.contains("王小明"));
    assert!(out2.contains("人物_001"));
    assert!(out2.contains("人民币"));
}

#[test]
fn test_level1_reversible_and_restore_batch() {
    let dir = temp_dir("batch_l1");
    let src_dir = dir.join("in").join("甲辰科技_资料");
    let out_dir = dir.join("out");
    let restore_dir = dir.join("restored");
    fs::create_dir_all(&src_dir).unwrap();

    fs::write(
        src_dir.join("甲辰科技_流水.txt"),
        "客户王小明 手机13812345678 账号6222024000012345678 订单ORD-2026",
    )
    .unwrap();
    fs::write(src_dir.join("~$锁文件.xlsx"), b"not-a-zip").unwrap();

    let sm = SensitiveMasker::new(None, vec!["ORD-2026".into()]);
    let nm = NameMasker::new(vec![]);
    let eng1 = Engine::new(
        vec![Rule {
            alias: "甲辰科技".into(),
            code: "A-深".into(),
        }],
        Some(sm),
        Some(nm),
    );

    let mut logger = Logger::default();
    process_batch(&dir.join("in"), &out_dir, &eng1, &mut logger, |_, _, _| {}).unwrap();

    // 验证临时锁文件被跳过
    assert!(logger
        .records
        .iter()
        .any(|r| r.path.contains("~$锁文件.xlsx") && r.status == "skipped"));

    // 验证目录名与文件名均已脱敏
    let masked_file = out_dir.join("A-深_资料").join("A-深_流水.txt");
    assert!(masked_file.exists(), "expected {:?}", masked_file);
    let masked_txt = fs::read_to_string(&masked_file).unwrap();
    assert!(!masked_txt.contains("13812345678"));
    assert!(!masked_txt.contains("6222024000012345678"));
    assert!(!masked_txt.contains("王小明"));
    assert!(!masked_txt.contains("ORD-2026"));

    // 保存还原钥匙并执行一键还原
    let key_path = dir.join("key.json");
    save_key_file(&key_path, &eng1.export_key_map(), "test").unwrap();
    let restore_eng = build_restore_engine(&load_key_file(&key_path).unwrap());

    let mut r_logger = Logger::default();
    process_batch(&masked_file, &restore_dir, &restore_eng, &mut r_logger, |_, _, _| {}).unwrap();
    let restored_file = restore_dir.join("甲辰科技_流水.txt");
    assert!(restored_file.exists());
    let restored_txt = fs::read_to_string(&restored_file).unwrap();
    assert!(restored_txt.contains("王小明"));
    assert!(restored_txt.contains("13812345678"));
    assert!(restored_txt.contains("6222024000012345678"));
    assert!(restored_txt.contains("ORD-2026"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_pdf_processor_redact_and_restore() {
    use mupdf::pdf::PdfDocument;
    use mupdf::shape::{Shape, TextOptions};
    use mupdf::{Document, Point, Size, TextPageFlags};

    let dir = temp_dir("pdf");
    let src = dir.join("in.pdf");
    let dst = dir.join("out.pdf");

    // 找一个本地 CJK 字体生成测试 PDF
    let font_bytes = [
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/Library/Fonts/Arial Unicode.ttf",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
    ]
    .iter()
    .find_map(|p| fs::read(p).ok())
    .expect("system CJK font required");

    let mut opts = TextOptions::default();
    opts.fontname = "cjk".into();
    opts.fontfile = Some(&font_bytes);
    opts.fontsize = 12.0;

    {
        let mut doc = PdfDocument::new();
        let mut page = doc.new_page(Size::A4).unwrap();
        let mut shape = Shape::new(&mut page).unwrap();
        shape
            .insert_text(
                Point::new(50.0, 100.0),
                "甲方：甲辰科技（深圳）有限公司 经办人王小明",
                &opts,
            )
            .unwrap()
            .commit(&mut doc, true)
            .unwrap();
        doc.save(src.to_str().unwrap()).unwrap();
    }

    let eng = Engine::new(
        vec![Rule {
            alias: "甲辰科技（深圳）有限公司".into(),
            code: "A-深".into(),
        }],
        None,
        Some(NameMasker::new(vec![])),
    );
    let res = processors::pdf::process(&src, &dst, &eng).unwrap();
    assert_eq!(res.status, "ok");
    assert!(res.hits >= 2);

    let out_doc = Document::open(dst.to_str().unwrap()).unwrap();
    let txt = out_doc
        .load_page(0)
        .unwrap()
        .to_text_page(TextPageFlags::empty())
        .unwrap()
        .to_text()
        .unwrap();
    assert!(txt.contains("A-深"), "got: {}", txt);
    assert!(txt.contains("人物_001"), "got: {}", txt);
    assert!(!txt.contains("甲辰科技"), "leaked: {}", txt);
    assert!(!txt.contains("王小明"), "leaked: {}", txt);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_pdf_sample_non_embedded_cjk() {
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../测试样本_123级/二级_综合核对报告.pdf");
    if !sample.exists() {
        return;
    }
    let dir = temp_dir("sample_pdf");
    let dst = dir.join("out.pdf");
    let eng = Engine::new(vec![], None, Some(NameMasker::new(vec![])));
    let res = processors::pdf::process(&sample, &dst, &eng).expect("should NOT skip china-s PDF");
    assert_eq!(res.status, "ok");
    assert!(res.hits >= 1, "expected hits on 赵敏/周芷若, got {}", res.hits);
    let _ = fs::remove_dir_all(&dir);
}
