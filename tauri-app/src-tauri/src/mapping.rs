use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CompanyRow {
    #[serde(default)]
    pub seq: String,
    #[serde(default)]
    pub full: String,
    #[serde(default)]
    pub short: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BankRow {
    #[serde(default)]
    pub seq: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub bank: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OtherRow {
    #[serde(default)]
    pub seq: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Tables {
    #[serde(default)]
    pub rows: Vec<CompanyRow>,
    #[serde(default)]
    pub banks: Vec<BankRow>,
    #[serde(default)]
    pub others: Vec<OtherRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub alias: String,
    pub code: String,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigData {
    pub tables: Tables,
    pub pan_alias_code: HashMap<String, String>,
}

pub fn load_config(path: &Path) -> Result<ConfigData, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取配置失败: {}", e))?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("JSON 格式错误: {}", e))?;
    if !val.is_object() {
        return Err("映射表格式无效：根节点必须是 JSON 对象".to_string());
    }
    if val.get("key_map").is_some()
        || val.get("type").and_then(|v| v.as_str()) == Some("desensitize_restore_key")
    {
        return Err("该文件是「还原钥匙」，请在「一键还原」页面选择".to_string());
    }
    let has_mapping_tables =
        val.get("rows").is_some() || val.get("banks").is_some() || val.get("others").is_some();
    let looks_like_patterns = val.get("placeholder").is_some()
        || val.get("ner").is_some()
        || val
            .get("rules")
            .and_then(|v| v.as_array())
            .map(|arr| {
                !arr.is_empty()
                    && arr
                        .iter()
                        .all(|it| it.get("pattern").is_some() && it.get("alias").is_none())
            })
            .unwrap_or(false);
    if !has_mapping_tables && looks_like_patterns {
        return Err(
            "该文件是「高级规则配置 (patterns.json)」，请在「高级规则」页面导入".to_string(),
        );
    }

    let mut tables = Tables::default();
    if let Some(arr) = val.get("rows") {
        tables.rows = serde_json::from_value(arr.clone()).unwrap_or_default();
    } else if let Some(arr) = val.get("rules").and_then(|v| v.as_array()) {
        // 兼容早期扁平 {rules:[{alias,code}]} 格式
        for item in arr {
            let alias = item.get("alias").and_then(|v| v.as_str()).unwrap_or("");
            let code = item.get("code").and_then(|v| v.as_str()).unwrap_or("");
            if !alias.is_empty() {
                tables.rows.push(CompanyRow {
                    full: alias.to_string(),
                    code: code.to_string(),
                    ..Default::default()
                });
            }
        }
    }
    if let Some(arr) = val.get("banks") {
        tables.banks = serde_json::from_value(arr.clone()).unwrap_or_default();
    }
    if let Some(arr) = val.get("others") {
        tables.others = serde_json::from_value(arr.clone()).unwrap_or_default();
    }

    let mut pan = HashMap::new();
    if let Some(obj) = val.get("pan_alias_code").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                pan.insert(k.clone(), s.to_string());
            }
        }
    }

    Ok(ConfigData {
        tables,
        pan_alias_code: pan,
    })
}

pub fn save_config(
    path: &Path,
    tables: &Tables,
    pan_alias_code: &HashMap<String, String>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;
        }
    }
    let rules = rules_for_level(tables, pan_alias_code, 2);
    let payload = serde_json::json!({
        "version": 5,
        "columns": {
            "rows": ["序号", "公司名称", "公司简称", "代号", "备注"],
            "banks": ["序号", "银行账号", "开户行", "代号", "备注"],
            "others": ["序号", "内容", "类型", "代号", "备注"],
        },
        "match_mode": "substring_case_insensitive",
        "ordering": "alias_length_desc",
        "pan_alias_code": pan_alias_code,
        "rows": tables.rows,
        "banks": tables.banks,
        "others": tables.others,
        "rules": rules,
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("写入配置失败: {}", e))
}

pub fn rules_for_level(
    tables: &Tables,
    pan_alias_code: &HashMap<String, String>,
    level: u8,
) -> Vec<Rule> {
    let mut alias_codes: HashMap<String, Vec<String>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    let mut push = |alias: &str, code: &str| {
        let a = alias.trim();
        let c = code.trim();
        if a.is_empty() || c.is_empty() {
            return;
        }
        if !alias_codes.contains_key(a) {
            order.push(a.to_string());
            alias_codes.insert(a.to_string(), Vec::new());
        }
        alias_codes.get_mut(a).unwrap().push(c.to_string());
    };

    for r in &tables.rows {
        let c = r.code.trim();
        if c.is_empty() {
            continue;
        }
        if !r.full.trim().is_empty() {
            push(&r.full, c);
        }
        for s in r.short.split('/') {
            if !s.trim().is_empty() {
                push(s, c);
            }
        }
    }

    if level != 3 {
        for b in &tables.banks {
            push(&b.account, &b.code);
        }
        for o in &tables.others {
            push(&o.text, &o.code);
        }
    }

    let mut out = Vec::with_capacity(order.len());
    for alias in order {
        let codes = &alias_codes[&alias];
        let mut unique: Vec<&String> = Vec::new();
        for c in codes {
            if !unique.contains(&c) {
                unique.push(c);
            }
        }
        let chosen = if unique.len() == 1 {
            unique[0].clone()
        } else if let Some(pan) = pan_alias_code.get(&alias) {
            pan.clone()
        } else {
            unique[0].clone()
        };
        out.push(Rule {
            alias,
            code: chosen,
        });
    }
    out
}
