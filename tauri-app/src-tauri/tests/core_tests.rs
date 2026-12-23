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

#[test]
fn test_mapping_xlsx_template_and_roundtrip() {
    use desensitize_tool_lib::mapping_io::{
        export_mapping_template_xlsx, export_mapping_xlsx, import_mapping_file,
    };

    let dir = temp_dir("mapping_xlsx");

    // 1. 生成模板并回读：3 张数据表解析正确、忽略「填写说明」、19 位银行账号精确保留为字符串
    let tpl_path = dir.join("模板.xlsx");
    export_mapping_template_xlsx(&tpl_path).unwrap();

    // 验证内部 XML：包含填写说明且样式定义了 numFmtId="49" 文本格式
    {
        let f = fs::File::open(&tpl_path).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        let mut wb = String::new();
        z.by_name("xl/workbook.xml").unwrap().read_to_string(&mut wb).unwrap();
        assert!(wb.contains("公司映射"));
        assert!(wb.contains("银行账户"));
        assert!(wb.contains("其他信息"));
        assert!(wb.contains("填写说明"));

        let mut styles = String::new();
        z.by_name("xl/styles.xml").unwrap().read_to_string(&mut styles).unwrap();
        assert!(styles.contains("numFmtId=\"49\""), "styles: {}", styles);

        let mut sheet2 = String::new();
        z.by_name("xl/worksheets/sheet2.xml")
            .unwrap()
            .read_to_string(&mut sheet2)
            .unwrap();
        assert!(sheet2.contains("6222020000000000001"));
        assert!(sheet2.contains("s=\"2\""));
    }

    let tpl_outcome = import_mapping_file(&tpl_path).unwrap();
    assert_eq!(tpl_outcome.source_kind, "xlsx");
    assert!(tpl_outcome.warnings.is_empty(), "warnings: {:?}", tpl_outcome.warnings);
    assert_eq!(tpl_outcome.tables.rows.len(), 2);
    assert_eq!(tpl_outcome.tables.banks.len(), 2);
    assert_eq!(tpl_outcome.tables.others.len(), 2);
    assert_eq!(tpl_outcome.tables.banks[0].account, "6222020000000000001");
    assert_eq!(tpl_outcome.tables.banks[0].code, "YH-01");

    // 2. 导出实际映射表（含 XML 特殊字符 & < > " '），不含「填写说明」，完整往返
    let tables = Tables {
        rows: vec![CompanyRow {
            seq: "1".into(),
            full: "A&B <控股> \"测试\"有限公司".into(),
            short: "A&B/测试'公司".into(),
            code: "C-01".into(),
            note: "含特殊字符 <tag> & 备注".into(),
        }],
        banks: vec![BankRow {
            seq: "1".into(),
            account: "6222029876543210123456".into(),
            bank: "中国工商银行<深圳>分行".into(),
            code: "YH-99".into(),
            note: "22位长账号".into(),
        }],
        others: vec![OtherRow {
            seq: "1".into(),
            text: "研发部 & 法务部 <核心区>".into(),
            kind: "部门".into(),
            code: "BM-01".into(),
            note: "".into(),
        }],
    };
    let exp_path = dir.join("export.xlsx");
    export_mapping_xlsx(&exp_path, &tables).unwrap();

    {
        let f = fs::File::open(&exp_path).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        let mut wb = String::new();
        z.by_name("xl/workbook.xml").unwrap().read_to_string(&mut wb).unwrap();
        assert!(!wb.contains("填写说明"), "导出表不应包含填写说明");
    }

    let rt = import_mapping_file(&exp_path).unwrap();
    assert_eq!(rt.source_kind, "xlsx");
    assert!(rt.warnings.is_empty());
    assert_eq!(rt.tables.rows.len(), 1);
    assert_eq!(rt.tables.rows[0].full, "A&B <控股> \"测试\"有限公司");
    assert_eq!(rt.tables.rows[0].short, "A&B/测试'公司");
    assert_eq!(rt.tables.rows[0].note, "含特殊字符 <tag> & 备注");
    assert_eq!(rt.tables.banks.len(), 1);
    assert_eq!(rt.tables.banks[0].account, "6222029876543210123456");
    assert_eq!(rt.tables.banks[0].bank, "中国工商银行<深圳>分行");
    assert_eq!(rt.tables.others.len(), 1);
    assert_eq!(rt.tables.others[0].text, "研发部 & 法务部 <核心区>");
    assert_eq!(rt.tables.others[0].kind, "部门");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mapping_xlsx_shared_strings_and_warnings() {
    use desensitize_tool_lib::mapping_io::import_mapping_file;

    let dir = temp_dir("mapping_xlsx_ss");
    let src = dir.join("shared.xlsx");
    {
        let f = fs::File::create(&src).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();

        z.start_file("[Content_Types].xml", opts).unwrap();
        z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();

        z.start_file("xl/workbook.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="说明文档" sheetId="1" r:id="rId1"/><sheet name="主体表" sheetId="2" r:id="rId2"/><sheet name="杂项页" sheetId="3" r:id="rId3"/></sheets></workbook>"#.as_bytes()).unwrap();

        z.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/></Relationships>"#).unwrap();

        z.start_file("xl/sharedStrings.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>公司全称</t></si><si><t>脱敏代号</t></si><si><r><t>星河</t></r><r><t>集团</t></r></si><si><t>XH-01</t></si><si><t>缺少代号公司</t></si></sst>"#.as_bytes()).unwrap();

        // sheet1: 说明文档 (should be ignored)
        z.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>随便写点说明</t></is></c></row></sheetData></worksheet>"#.as_bytes()).unwrap();

        // sheet2: valid company table using sharedStrings + rich text + 1 row missing code
        z.start_file("xl/worksheets/sheet2.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="C2" t="s"><v>3</v></c></row><row r="5"><c r="A5" t="s"><v>4</v></c></row></sheetData></worksheet>"#.as_bytes()).unwrap();

        // sheet3: unrecognized headers (should warn)
        z.start_file("xl/worksheets/sheet3.xml", opts).unwrap();
        z.write_all(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>列A</t></is></c><c r="B1" t="inlineStr"><is><t>列B</t></is></c></row></sheetData></worksheet>"#.as_bytes()).unwrap();

        z.finish().unwrap();
    }

    let out = import_mapping_file(&src).unwrap();
    assert_eq!(out.tables.rows.len(), 1);
    assert_eq!(out.tables.rows[0].full, "星河集团");
    assert_eq!(out.tables.rows[0].code, "XH-01");
    assert!(
        out.warnings.iter().any(|w| w.contains("主体表") && w.contains("第 5 行")),
        "warnings: {:?}",
        out.warnings
    );
    assert!(
        out.warnings.iter().any(|w| w.contains("杂项页") && w.contains("未识别到标准表头")),
        "warnings: {:?}",
        out.warnings
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mapping_csv_utf8_bom_gb18030_and_routing() {
    use desensitize_tool_lib::mapping_io::import_mapping_file;

    let dir = temp_dir("mapping_csv");

    // 1. UTF-8 with BOM + quoted commas + escaped quotes + missing code warning
    let utf8_csv = dir.join("companies.csv");
    let content = "\u{FEFF}序号,公司名称,公司简称,代号,备注\r\n\
1,\"Alpha, \"\"Beta\"\" Co., Ltd.\",Alpha/Beta,C-A,\"含逗号,与引号\"\r\n\
2,缺失代号有限公司,缺代号,,应触发警告\r\n";
    fs::write(&utf8_csv, content.as_bytes()).unwrap();

    let out1 = import_mapping_file(&utf8_csv).unwrap();
    assert_eq!(out1.source_kind, "csv");
    assert_eq!(out1.tables.rows.len(), 1);
    assert_eq!(out1.tables.rows[0].full, "Alpha, \"Beta\" Co., Ltd.");
    assert_eq!(out1.tables.rows[0].note, "含逗号,与引号");
    assert_eq!(out1.warnings.len(), 1);
    assert!(out1.warnings[0].contains("第 3 行"), "warn: {:?}", out1.warnings);

    // 2. GB18030 encoded Chinese bank CSV
    let gbk_csv = dir.join("banks_gbk.csv");
    let gbk_text = "序号,银行账号,开户行,代号,备注\n1,6222021111222233334,招商银行深圳分行,YH-01,主账户\n";
    let (encoded, _, _) = encoding_rs::GB18030.encode(gbk_text);
    fs::write(&gbk_csv, encoded.as_ref()).unwrap();

    let out2 = import_mapping_file(&gbk_csv).unwrap();
    assert_eq!(out2.source_kind, "csv");
    assert!(out2.warnings.is_empty());
    assert_eq!(out2.tables.banks.len(), 1);
    assert_eq!(out2.tables.banks[0].account, "6222021111222233334");
    assert_eq!(out2.tables.banks[0].bank, "招商银行深圳分行");
    assert_eq!(out2.tables.banks[0].code, "YH-01");

    // 3. Mixed CSV with 分类 routing column
    let mixed_csv = dir.join("mixed.csv");
    fs::write(
        &mixed_csv,
        "分类,内容,代号,备注\n公司,甲辰科技有限公司,A-01,公司项\n银行,621483000011112222,YH-02,银行项\n其他,高新南一道99号,DZ-01,地址项\n",
    )
    .unwrap();
    let out3 = import_mapping_file(&mixed_csv).unwrap();
    assert_eq!(out3.tables.rows.len(), 1);
    assert_eq!(out3.tables.rows[0].full, "甲辰科技有限公司");
    assert_eq!(out3.tables.banks.len(), 1);
    assert_eq!(out3.tables.banks[0].account, "621483000011112222");
    assert_eq!(out3.tables.others.len(), 1);
    assert_eq!(out3.tables.others[0].text, "高新南一道99号");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_merge_tables_append_dedup_and_invalid_files() {
    use desensitize_tool_lib::mapping_io::{import_mapping_file, merge_tables};

    let existing = Tables {
        rows: vec![CompanyRow {
            seq: "1".into(),
            full: "Alpha Corp".into(),
            short: "Alpha".into(),
            code: "A-01".into(),
            note: "".into(),
        }],
        banks: vec![BankRow {
            seq: "1".into(),
            account: "6222020000000000001".into(),
            bank: "示例银行".into(),
            code: "YH-01".into(),
            note: "".into(),
        }],
        others: vec![OtherRow {
            seq: "1".into(),
            text: "PRJ-001".into(),
            kind: "项目".into(),
            code: "XM-01".into(),
            note: "".into(),
        }],
    };

    let incoming = Tables {
        rows: vec![
            // 大小写不同但内容重复，应跳过
            CompanyRow {
                seq: "".into(),
                full: "alpha corp".into(),
                short: "ALPHA".into(),
                code: "a-01".into(),
                note: "dup".into(),
            },
            // 新行且 seq 为空，应自动编号为 "2"
            CompanyRow {
                seq: "".into(),
                full: "Beta Corp".into(),
                short: "Beta".into(),
                code: "B-01".into(),
                note: "".into(),
            },
        ],
        banks: vec![
            BankRow {
                seq: "".into(),
                account: "6222020000000000001".into(),
                bank: "示例银行".into(),
                code: "yh-01".into(),
                note: "".into(),
            },
            BankRow {
                seq: "".into(),
                account: "6222020000000000002".into(),
                bank: "新银行".into(),
                code: "YH-02".into(),
                note: "".into(),
            },
        ],
        others: vec![
            OtherRow {
                seq: "".into(),
                text: "prj-001".into(),
                kind: "项目".into(),
                code: "xm-01".into(),
                note: "".into(),
            },
            OtherRow {
                seq: "".into(),
                text: "PRJ-002".into(),
                kind: "项目".into(),
                code: "XM-02".into(),
                note: "".into(),
            },
        ],
    };

    let (merged, stats) = merge_tables(&existing, incoming.clone(), "append");
    assert_eq!(stats.added, 3);
    assert_eq!(stats.skipped_dups, 3);
    assert_eq!(merged.rows.len(), 2);
    assert_eq!(merged.rows[1].seq, "2");
    assert_eq!(merged.banks.len(), 2);
    assert_eq!(merged.banks[1].seq, "2");
    assert_eq!(merged.others.len(), 2);
    assert_eq!(merged.others[1].seq, "2");

    let (replaced, rep_stats) = merge_tables(&existing, incoming, "replace");
    assert_eq!(rep_stats.added, 6);
    assert_eq!(rep_stats.skipped_dups, 0);
    assert_eq!(replaced.rows.len(), 2);

    // 跨格式与非法文件错误处理
    let dir = temp_dir("mapping_invalid");

    let txt_path = dir.join("unsupported.txt");
    fs::write(&txt_path, "hello").unwrap();
    let err_txt = import_mapping_file(&txt_path).unwrap_err();
    assert!(err_txt.contains("不支持的文件格式"), "got: {}", err_txt);

    let bad_csv = dir.join("bad_headers.csv");
    fs::write(&bad_csv, "列1,列2,列3\na,b,c\n").unwrap();
    let err_csv = import_mapping_file(&bad_csv).unwrap_err();
    assert!(err_csv.contains("下载 Excel 模板"), "got: {}", err_csv);

    let bad_xlsx = dir.join("broken.xlsx");
    fs::write(&bad_xlsx, b"not a zip file").unwrap();
    assert!(import_mapping_file(&bad_xlsx).is_err());

    let valid_json = dir.join("rules.json");
    fs::write(
        &valid_json,
        r#"{"rows":[{"seq":"1","full":"甲辰科技","short":"甲辰","code":"A-1","note":""}]}"#,
    )
    .unwrap();
    let json_out = import_mapping_file(&valid_json).unwrap();
    assert_eq!(json_out.source_kind, "json");
    assert_eq!(json_out.tables.rows.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}
