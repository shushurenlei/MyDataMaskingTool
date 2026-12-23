//! 通用规则包：占位符模板、敏感识别规则、忽略词与离线人名配置。
//!
//! 所有可自定义内容都在 `config/patterns.json`（运行时程序同级目录优先，
//! 缺失时回落到编译进二进制的内置默认值）。本模块不包含任何公司映射数据。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const INTERNAL_PATTERNS: &str = include_str!("../../../config/patterns.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    #[serde(rename = "type", default = "default_action_type")]
    pub kind: String,
    #[serde(default)]
    pub reversible: bool,
    #[serde(default)]
    pub keep_head: usize,
    #[serde(default)]
    pub keep_tail: usize,
    #[serde(default)]
    pub mask_char: String,
    #[serde(default)]
    pub replacement: String,
}

fn default_action_type() -> String {
    "code".to_string()
}

impl Default for Action {
    fn default() -> Self {
        Self {
            kind: default_action_type(),
            reversible: false,
            keep_head: 0,
            keep_tail: 0,
            mask_char: String::new(),
            replacement: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatternRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub capture_group: Option<usize>,
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub levels: Vec<u8>,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub validators: Vec<String>,
    #[serde(default)]
    pub context_words: Vec<String>,
    #[serde(default = "default_context_chars")]
    pub context_chars: usize,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default)]
    pub action: Action,
}

fn default_kind() -> String {
    "regex".to_string()
}
fn default_true() -> bool {
    true
}
fn default_context_chars() -> usize {
    12
}
fn default_priority() -> i32 {
    100
}

impl Default for PatternRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            kind: default_kind(),
            pattern: String::new(),
            capture_group: None,
            prefix: String::new(),
            enabled: true,
            levels: vec![1],
            case_sensitive: false,
            whole_word: false,
            validators: Vec::new(),
            context_words: Vec::new(),
            context_chars: default_context_chars(),
            priority: default_priority(),
            action: Action::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaceholderConfig {
    #[serde(default = "default_code_template")]
    pub code_template: String,
    #[serde(default = "default_prefix")]
    pub default_prefix: String,
    #[serde(default = "default_name_prefix")]
    pub name_prefix: String,
    #[serde(default = "default_tail_suffix")]
    pub tail_suffix: String,
    #[serde(default = "default_tail_len")]
    pub tail_len: usize,
}

fn default_code_template() -> String {
    "{prefix}{seq:03}".to_string()
}
fn default_prefix() -> String {
    "字段_".to_string()
}
fn default_name_prefix() -> String {
    "人物_".to_string()
}
fn default_tail_suffix() -> String {
    "(尾号{tail})".to_string()
}
fn default_tail_len() -> usize {
    4
}

impl Default for PlaceholderConfig {
    fn default() -> Self {
        Self {
            code_template: default_code_template(),
            default_prefix: default_prefix(),
            name_prefix: default_name_prefix(),
            tail_suffix: default_tail_suffix(),
            tail_len: default_tail_len(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub non_name_words: Vec<String>,
    #[serde(default)]
    pub surnames: String,
    #[serde(default)]
    pub compound_surnames: Vec<String>,
}

impl Default for NerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            non_name_words: Vec::new(),
            surnames: String::new(),
            compound_surnames: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatternConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub placeholder: PlaceholderConfig,
    #[serde(default)]
    pub rules: Vec<PatternRule>,
    #[serde(default)]
    pub custom_words: Vec<String>,
    #[serde(default)]
    pub ignore_words: Vec<String>,
    #[serde(default)]
    pub ner: NerConfig,
}

fn default_version() -> u32 {
    1
}

impl Default for PatternConfig {
    fn default() -> Self {
        Self {
            version: 1,
            placeholder: PlaceholderConfig::default(),
            rules: Vec::new(),
            custom_words: Vec::new(),
            ignore_words: Vec::new(),
            ner: NerConfig::default(),
        }
    }
}

/// 编译进二进制的内置默认规则包。
pub fn builtin_patterns() -> PatternConfig {
    serde_json::from_str(INTERNAL_PATTERNS).unwrap_or_default()
}

/// 读取规则包；文件不存在或解析失败时返回内置默认值。
pub fn load_patterns(path: Option<&Path>) -> PatternConfig {
    if let Some(p) = path {
        if p.is_file() {
            if let Ok(raw) = fs::read_to_string(p) {
                if let Ok(cfg) = serde_json::from_str::<PatternConfig>(&raw) {
                    return cfg;
                }
            }
        }
    }
    builtin_patterns()
}

pub fn load_patterns_strict(path: &Path) -> Result<PatternConfig, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取规则配置失败: {}", e))?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("规则配置 JSON 格式错误: {}", e))?;
    if !val.is_object() {
        return Err("规则配置格式无效：根节点必须是 JSON 对象".to_string());
    }
    if val.get("key_map").is_some()
        || val.get("type").and_then(|v| v.as_str()) == Some("desensitize_restore_key")
    {
        return Err("该文件是「还原钥匙」，请在「一键还原」页面选择".to_string());
    }
    let looks_like_mapping = val.get("rows").is_some()
        || val.get("banks").is_some()
        || val.get("others").is_some()
        || val.get("pan_alias_code").is_some()
        || val
            .get("rules")
            .and_then(|v| v.as_array())
            .map(|arr| {
                !arr.is_empty()
                    && arr
                        .iter()
                        .all(|it| it.get("alias").is_some() && it.get("pattern").is_none())
            })
            .unwrap_or(false);
    if looks_like_mapping {
        return Err(
            "该文件是「公司映射表 (rules.json)」，请在「批量脱敏 → 公司映射表」中导入".to_string(),
        );
    }
    let has_known_key = ["rules", "placeholder", "ner", "ignore_words", "custom_words"]
        .iter()
        .any(|k| val.get(*k).is_some());
    if !has_known_key {
        return Err("该文件不是有效的规则配置文件（缺少 rules / placeholder / ner 等字段）".to_string());
    }
    serde_json::from_value(val).map_err(|e| format!("规则配置 JSON 格式错误: {}", e))
}

pub fn save_patterns(path: &Path, cfg: &PatternConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;
        }
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("写入规则包失败: {}", e))
}

/// 按 `{prefix}` `{seq}` `{seq:03}` `{tail}` 渲染代号模板。
pub fn render_template(template: &str, prefix: &str, seq: usize, tail: Option<&str>) -> String {
    let mut out = String::with_capacity(template.len() + prefix.len() + 8);
    let bytes = template.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel_end) = template[i..].find('}') {
                let end = i + rel_end;
                let token = &template[i + 1..end];
                if token == "prefix" {
                    out.push_str(prefix);
                    i = end + 1;
                    continue;
                }
                if token == "tail" {
                    out.push_str(tail.unwrap_or(""));
                    i = end + 1;
                    continue;
                }
                if token == "seq" {
                    out.push_str(&seq.to_string());
                    i = end + 1;
                    continue;
                }
                if let Some(width_s) = token.strip_prefix("seq:") {
                    if let Ok(width) = width_s.parse::<usize>() {
                        out.push_str(&format!("{:0width$}", seq, width = width));
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 生成占位符代号：prefix 与全局模板统一决定格式（如 `账号_001`）。
pub fn format_code(template: &str, prefix: &str, seq: usize) -> String {
    render_template(template, prefix, seq, None)
}

/// 生成“保留后 N 位”展示串（如 `账号_001(尾号1234)`）。
pub fn format_masked_tail(ph: &PlaceholderConfig, prefix: &str, seq: usize, tail: &str) -> String {
    let code = format_code(&ph.code_template, prefix, seq);
    let suffix = render_template(&ph.tail_suffix, prefix, 0, Some(tail));
    format!("{}{}", code, suffix)
}

pub fn validate_cn_id(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() != 18 {
        return false;
    }
    let weights = [7u32, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    let mut sum = 0u32;
    for (i, w) in weights.iter().enumerate() {
        match chars[i].to_digit(10) {
            Some(d) => sum += d * w,
            None => return false,
        }
    }
    let check = "10X98765432"
        .chars()
        .nth((sum % 11) as usize)
        .unwrap_or('0');
    chars[17].to_ascii_uppercase() == check
}

pub fn validate_luhn(value: &str) -> bool {
    let digits: Vec<u32> = value.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() < 8 {
        return false;
    }
    let mut sum = 0u32;
    let mut alt = false;
    for d in digits.iter().rev() {
        let mut v = *d;
        if alt {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        alt = !alt;
    }
    sum % 10 == 0
}
