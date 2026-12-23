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
use std::io::{Read, Write};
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

#[test]
fn test_custom_patterns_actions_and_placeholder_template() {
    use desensitize_tool_lib::rules::{
        builtin_patterns, format_code, load_patterns_strict, render_template, Action, PatternRule,
    };

    let mut cfg = builtin_patterns();
    assert!(!cfg.rules.is_empty(), "内置规则包应包含默认敏感规则");

    // 自定义占位符模板：前缀-序号
    cfg.placeholder.code_template = "{prefix}-{seq:04}".to_string();
    cfg.placeholder.default_prefix = "敏感_".to_string();

    // 自定义关键词规则：掩码保留前2后2
    cfg.rules.push(PatternRule {
        id: "order_no".into(),
        label: "订单号".into(),
        kind: "literal".into(),
        pattern: "ORD-".into(),
        prefix: "订单_".into(),
        levels: vec![1],
        priority: 200,
        action: Action {
            kind: "mask".into(),
            keep_head: 1,
            keep_tail: 1,
            mask_char: "*".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    // 校验器：只认通过 Luhn 的 16 位卡号
    cfg.rules.push(PatternRule {
        id: "luhn_card".into(),
        label: "Luhn 卡号".into(),
        kind: "regex".into(),
        pattern: r"(\d{16})".into(),
        capture_group: Some(1),
        prefix: "卡_".into(),
        levels: vec![1],
        validators: vec!["luhn".into()],
        priority: 300,
        action: Action {
            kind: "code".into(),
            reversible: true,
            ..Default::default()
        },
        ..Default::default()
    });
    cfg.ignore_words.push("人民币".into());

    let sm = SensitiveMasker::from_patterns(&cfg, 1, None, vec![], vec![]);
    let out = sm.apply_with_fallback::<fn(&str) -> String>(
        "订单ORD-20260101 卡4111111111111111 卡1234567890123456 手机13812345678 人民币",
        None,
    );
    assert!(out.contains("订单O**-"), "mask got: {}", out);
    assert!(out.contains("卡卡_-0001"), "luhn/code got: {}", out);
    assert!(out.contains("手机手机_-0001"), "phone got: {}", out);
    assert!(!out.contains("4111111111111111"), "luhn leak: {}", out);
    // 非 Luhn 数字不会被 luhn_card 规则命中（由内置银行账号规则兜底）
    assert!(!out.contains("卡卡_-0002"), "non-luhn should not hit luhn rule: {}", out);

    assert_eq!(format_code("{prefix}{seq:03}", "账号_", 7), "账号_007");
    assert_eq!(render_template("{prefix}-{seq:04}", "卡", 7, None), "卡-0007");

    // 规则包 JSON 读写
    let dir = temp_dir("patterns_io");
    let p = dir.join("patterns.json");
    desensitize_tool_lib::rules::save_patterns(&p, &cfg).unwrap();
    let loaded = load_patterns_strict(&p).unwrap();
    assert_eq!(loaded.rules.len(), cfg.rules.len());
    assert_eq!(loaded.placeholder.code_template, "{prefix}-{seq:04}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ignore_tokens_and_metadata_clean_and_csv_pptx() {
    use desensitize_tool_lib::rules::builtin_patterns;

    let dir = temp_dir("features");
    // 忽略词：命中映射但被忽略时保持原样
    let mut eng = Engine::new(
        vec![Rule {
            alias: "甲辰科技".into(),
            code: "A-深".into(),
        }],
        None,
        None,
    );
    eng.ignore_tokens.insert("甲辰科技".to_string());
    assert_eq!(eng.apply("甲辰科技 与 甲辰科技"), "甲辰科技 与 甲辰科技");
    eng.ignore_tokens.clear();
    assert_eq!(eng.apply("甲辰科技"), "A-深");

    // csv 按文本处理
    let csv_src = dir.join("a.csv");
    let csv_dst = dir.join("a_out.csv");
    fs::write(&csv_src, "公司,金额\n甲辰科技,100\n").unwrap();
    let res = processors::txt::process(&csv_src, &csv_dst, &eng).unwrap();
    assert_eq!(res.status, "ok");
    assert!(fs::read_to_string(&csv_dst).unwrap().contains("A-深"));

    // docx 元数据清理：直接验证 sanitize_metadata_xml
    let core = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">
<dc:creator>张三</dc:creator><dc:title>秘密标题</dc:title><dc:subject>主题</dc:subject><cp:lastModifiedBy>李四</cp:lastModifiedBy></cp:coreProperties>";
    let clean = processors::sanitize_metadata_xml(core.as_bytes());
    let clean_s = String::from_utf8_lossy(&clean);
    assert!(!clean_s.contains("张三"), "{}", clean_s);
    assert!(!clean_s.contains("秘密标题"), "{}", clean_s);
    assert!(clean_s.contains("coreProperties"));

    // 占位符模板生效于内置规则
    let mut cfg = builtin_patterns();
    cfg.placeholder.code_template = "[{prefix}{seq}]".to_string();
    let sm = SensitiveMasker::from_patterns(&cfg, 1, None, vec![], vec![]);
    let masked = sm.apply_with_fallback::<fn(&str) -> String>("手机13812345678", None);
    assert!(masked.contains("[手机_1]"), "got: {}", masked);

    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn test_pptx_processor_and_metadata() {
    let dir = temp_dir("pptx");
    let src = dir.join("a.pptx");
    let dst = dir.join("out.pptx");
    {
        let f = fs::File::create(&src).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", opts).unwrap();
        z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();
        z.start_file("ppt/slides/slide1.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>甲方：甲辰科技（深圳）有限公司</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#.as_bytes()).unwrap();
        z.start_file("docProps/core.xml", opts).unwrap();
        z.write_all("<?xml version=\"1.0\" encoding=\"UTF-8\"?><cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:creator>张三</dc:creator></cp:coreProperties>".as_bytes()).unwrap();
        z.finish().unwrap();
    }
    let mut eng = Engine::new(
        vec![Rule { alias: "甲辰科技（深圳）有限公司".into(), code: "A-深".into() }],
        None,
        None,
    );
    eng.strip_metadata = true;
    let res = processors::pptx::process(&src, &dst, &eng).unwrap();
    assert_eq!(res.status, "ok");
    assert!(res.hits >= 1);
    let txt = processors::extract_text(&dst).unwrap();
    assert!(txt.contains("A-深"), "got: {}", txt);
    assert!(!txt.contains("甲辰科技"), "leaked: {}", txt);
    let f = fs::File::open(&dst).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut core = String::new();
    z.by_name("docProps/core.xml").unwrap().read_to_string(&mut core).unwrap();
    assert!(!core.contains("张三"), "metadata leaked: {}", core);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_cross_import_guards_and_level_scoped_rules() {
    use desensitize_tool_lib::mapping::load_config;
    use desensitize_tool_lib::rules::{
        builtin_patterns, load_patterns_strict, save_patterns, Action, PatternRule,
    };

    let dir = temp_dir("cross_import_and_levels");

    // 1. 互导防呆校验：patterns.json 不能当 rules.json 导入，rules.json / 还原钥匙不能当 patterns.json 导入
    let pat_file = dir.join("patterns.json");
    save_patterns(&pat_file, &builtin_patterns()).unwrap();
    let err_pat_as_rules = load_config(&pat_file).unwrap_err();
    assert!(err_pat_as_rules.contains("高级规则配置"), "got: {}", err_pat_as_rules);

    let rules_file = dir.join("rules.json");
    fs::write(
        &rules_file,
        r#"{"rows":[{"full":"甲辰科技","code":"A-深"}],"rules":[{"alias":"甲辰科技","code":"A-深"}]}"#,
    )
    .unwrap();
    let err_rules_as_pat = load_patterns_strict(&rules_file).unwrap_err();
    assert!(err_rules_as_pat.contains("公司映射表"), "got: {}", err_rules_as_pat);

    let key_file = dir.join("key.json");
    let mut km = HashMap::new();
    km.insert("账号_001".to_string(), "6222021234567890123".to_string());
    save_key_file(&key_file, &km, "test").unwrap();
    let err_key_as_rules = load_config(&key_file).unwrap_err();
    assert!(err_key_as_rules.contains("还原钥匙"), "got: {}", err_key_as_rules);
    let err_key_as_pat = load_patterns_strict(&key_file).unwrap_err();
    assert!(err_key_as_pat.contains("还原钥匙"), "got: {}", err_key_as_pat);

    // 2. 保密等级作用域：默认内置四项仅在一级生效；自定义 [1, 2] 规则在二级生效但不在三级生效
    let mut cfg = builtin_patterns();
    let sm_l2_default = SensitiveMasker::from_patterns(&cfg, 2, None, vec![], vec![]);
    assert!(!sm_l2_default.has_rules(), "默认内置规则不应在二级生效");

    cfg.rules.push(PatternRule {
        id: "proj_code".into(),
        label: "项目编号".into(),
        kind: "regex".into(),
        pattern: r"PRJ-\d{4}".into(),
        prefix: "项目_".into(),
        levels: vec![1, 2],
        priority: 150,
        action: Action {
            kind: "code".into(),
            reversible: false,
            ..Default::default()
        },
        ..Default::default()
    });
    let sm_l2 = SensitiveMasker::from_patterns(&cfg, 2, None, vec![], vec!["PRJ-0000".into()]);
    assert!(sm_l2.has_rules());
    let out_l2 = sm_l2.apply_with_fallback::<fn(&str) -> String>(
        "项目PRJ-1024 豁免PRJ-0000 手机13812345678",
        None,
    );
    assert!(out_l2.contains("项目_001"), "got: {}", out_l2);
    assert!(!out_l2.contains("PRJ-1024"), "got: {}", out_l2);
    assert!(out_l2.contains("PRJ-0000"), "ignored token should stay: {}", out_l2);
    assert!(out_l2.contains("13812345678"), "L1 builtin phone should not hit on L2: {}", out_l2);

    let sm_l3 = SensitiveMasker::from_patterns(&cfg, 3, None, vec![], vec![]);
    assert!(!sm_l3.has_rules(), "levels=[1,2] 规则不应在三级生效");

    let _ = fs::remove_dir_all(&dir);
}
