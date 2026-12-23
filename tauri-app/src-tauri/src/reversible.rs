//! 一级保密：高敏字段识别、可逆代号映射与还原钥匙读写。
//!
//! 识别规则来自 `config/patterns.json`（通用规则包），支持：
//! - 字面量 / 正则 / 上下文词 / 校验器 / 忽略词 / 优先级
//! - 替换动作：可逆/不可逆代号、保留前后缀掩码、固定占位符、删除
//! - 占位符模板 `{prefix}{seq:03}` 与尾号格式可配置

use crate::engine::Engine;
use crate::mapping::Rule;
use crate::rules::{
    format_code, format_masked_tail, validate_cn_id, validate_luhn, Action, PatternConfig,
    PatternRule, PlaceholderConfig,
};
use chrono::Local;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

struct CompiledSpec {
    rx: Regex,
    group: usize,
    rule: PatternRule,
}

struct SensitiveState {
    val_to_code: HashMap<(String, String), String>,
    code_to_val: HashMap<String, String>,
    seqs: HashMap<String, usize>,
}

pub struct SensitiveMasker {
    specs: Vec<CompiledSpec>,
    placeholder: PlaceholderConfig,
    ignore_words: HashSet<String>,
    state: Mutex<SensitiveState>,
}

fn compile_rule(rule: &PatternRule) -> Option<CompiledSpec> {
    let pat = rule.pattern.trim();
    if pat.is_empty() {
        return None;
    }
    let (body, default_group) = if rule.kind.eq_ignore_ascii_case("literal") {
        (regex::escape(pat), 0usize)
    } else {
        (pat.to_string(), 0usize)
    };
    let (final_pat, auto_group) = if rule.whole_word {
        (
            format!(
                r"(?:^|[^0-9A-Za-z_\u{{4e00}}-\u{{9fff}}])({})(?:$|[^0-9A-Za-z_\u{{4e00}}-\u{{9fff}}])",
                body
            ),
            1usize,
        )
    } else {
        (body, default_group)
    };
    let rx = RegexBuilder::new(&final_pat)
        .case_insensitive(!rule.case_sensitive)
        .size_limit(64 * 1024 * 1024)
        .build()
        .ok()?;
    let group = rule.capture_group.unwrap_or(auto_group);
    Some(CompiledSpec {
        rx,
        group,
        rule: rule.clone(),
    })
}

fn context_window(text: &str, start: usize, end: usize, n: usize) -> String {
    let mut out = String::new();
    let before: Vec<char> = text[..start].chars().rev().take(n).collect();
    for c in before.into_iter().rev() {
        out.push(c);
    }
    out.push_str(&text[start..end]);
    for c in text[end..].chars().take(n) {
        out.push(c);
    }
    out
}

fn passes_validators(rule: &PatternRule, value: &str) -> bool {
    if rule.validators.is_empty() {
        return true;
    }
    for v in &rule.validators {
        let ok = match v.as_str() {
            "cn_id" => validate_cn_id(value),
            "luhn" => validate_luhn(value),
            "digits" => value.chars().all(|c| c.is_ascii_digit()),
            _ => true,
        };
        if ok {
            return true;
        }
    }
    false
}

fn mask_value(value: &str, action: &Action) -> String {
    let chars: Vec<char> = value.chars().collect();
    let head = action.keep_head.min(chars.len());
    let tail = action.keep_tail.min(chars.len().saturating_sub(head));
    let middle = chars.len().saturating_sub(head + tail);
    let mask_char = if action.mask_char.is_empty() {
        "*"
    } else {
        action.mask_char.as_str()
    };
    let mut out = String::new();
    for c in &chars[..head] {
        out.push(*c);
    }
    for _ in 0..middle {
        out.push_str(mask_char);
    }
    for c in &chars[chars.len() - tail..] {
        out.push(*c);
    }
    out
}

impl SensitiveMasker {
    /// 兼容旧接口：使用内置规则包，None 表示启用全部内置规则。
    pub fn new(enabled_builtins: Option<Vec<String>>, custom_fields: Vec<String>) -> Self {
        let cfg = crate::rules::builtin_patterns();
        Self::from_patterns(&cfg, 1, enabled_builtins, custom_fields, Vec::new())
    }

    /// 按规则包、保密等级与界面选项构建掩码器。
    pub fn from_patterns(
        cfg: &PatternConfig,
        level: u8,
        enabled_builtins: Option<Vec<String>>,
        custom_fields: Vec<String>,
        extra_ignore: Vec<String>,
    ) -> Self {
        let builtin_ids: HashSet<&str> = ["id_card", "bank_card", "phone", "email"]
            .into_iter()
            .collect();
        let enabled_set: Option<HashSet<String>> =
            enabled_builtins.map(|v| v.into_iter().collect());

        let mut rules: Vec<PatternRule> = Vec::new();
        for r in &cfg.rules {
            if !r.enabled {
                continue;
            }
            if !r.levels.is_empty() && !r.levels.contains(&level) {
                continue;
            }
            if let Some(ref set) = enabled_set {
                if level == 1 && builtin_ids.contains(r.id.as_str()) && !set.contains(&r.id) {
                    continue;
                }
            }
            rules.push(r.clone());
        }
        if level == 1 {
            for kw in cfg.custom_words.iter().chain(custom_fields.iter()) {
                let trimmed = kw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                rules.push(PatternRule {
                    id: format!("custom_{}", trimmed),
                    label: "自定义敏感词".to_string(),
                    kind: "literal".to_string(),
                    pattern: trimmed.to_string(),
                    prefix: cfg.placeholder.default_prefix.clone(),
                    levels: vec![1],
                    enabled: true,
                    priority: 200,
                    action: Action {
                        kind: "code".to_string(),
                        reversible: true,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            }
        }
        // 优先级高的先参与“同起点更长优先”排序
        let mut specs: Vec<CompiledSpec> = rules.iter().filter_map(compile_rule).collect();
        specs.sort_by(|a, b| b.rule.priority.cmp(&a.rule.priority));

        let mut ignore_words: HashSet<String> = cfg.ignore_words.iter().cloned().collect();
        ignore_words.extend(extra_ignore.into_iter().filter(|w| !w.is_empty()));

        Self {
            specs,
            placeholder: cfg.placeholder.clone(),
            ignore_words,
            state: Mutex::new(SensitiveState {
                val_to_code: HashMap::new(),
                code_to_val: HashMap::new(),
                seqs: HashMap::new(),
            }),
        }
    }

    pub fn has_rules(&self) -> bool {
        !self.specs.is_empty()
    }

    fn assign_code(&self, value: &str, prefix: &str, reversible: bool) -> (String, usize) {
        let mut st = self.state.lock().unwrap();
        let key = (prefix.to_string(), value.to_string());
        if let Some(c) = st.val_to_code.get(&key).cloned() {
            let seq = *st.seqs.get(prefix).unwrap_or(&1);
            if reversible && !st.code_to_val.contains_key(&c) {
                st.code_to_val.insert(c.clone(), value.to_string());
            }
            return (c, seq);
        }
        let n = *st.seqs.get(prefix).unwrap_or(&0) + 1;
        st.seqs.insert(prefix.to_string(), n);
        let code = format_code(&self.placeholder.code_template, prefix, n);
        st.val_to_code.insert(key, code.clone());
        if reversible {
            st.code_to_val.insert(code.clone(), value.to_string());
        }
        (code, n)
    }

    /// 为同一原值分配确定性的可还原代号（同批内同值同码）。
    pub fn code_for(&self, value: &str, prefix: &str) -> String {
        self.assign_code(value, prefix, true).0
    }

    /// 保留后 N 位的可逆代号：如 账号_001(尾号1234)。
    pub fn mask_last4(&self, value: &str, prefix: &str) -> String {
        let (code, seq) = self.assign_code(value, prefix, true);
        let chars: Vec<char> = value.chars().collect();
        let tail_len = self.placeholder.tail_len.max(1);
        let tail: String = if chars.len() >= tail_len {
            chars[chars.len() - tail_len..].iter().collect()
        } else {
            value.to_string()
        };
        let display = format_masked_tail(&self.placeholder, prefix, seq, &tail);
        if display != code {
            self.state
                .lock()
                .unwrap()
                .code_to_val
                .insert(display.clone(), value.to_string());
        }
        display
    }

    fn replacement_for(&self, rule: &PatternRule, value: &str) -> String {
        let prefix = if rule.prefix.is_empty() {
            self.placeholder.default_prefix.as_str()
        } else {
            rule.prefix.as_str()
        };
        match rule.action.kind.as_str() {
            "remove" => String::new(),
            "placeholder" => rule.action.replacement.replace("{value}", value),
            "mask" => mask_value(value, &rule.action),
            _ => {
                // code：可逆/不可逆代号；keep_tail>0 时展示尾号后缀
                let (code, seq) = self.assign_code(value, prefix, rule.action.reversible);
                if rule.action.keep_tail > 0 {
                    let chars: Vec<char> = value.chars().collect();
                    let tail_len = rule.action.keep_tail.min(chars.len());
                    let tail: String = chars[chars.len() - tail_len..].iter().collect();
                    let display = format_masked_tail(&self.placeholder, prefix, seq, &tail);
                    if rule.action.reversible && display != code {
                        self.state
                            .lock()
                            .unwrap()
                            .code_to_val
                            .insert(display.clone(), value.to_string());
                    }
                    display
                } else {
                    code
                }
            }
        }
    }

    fn find_matches(&self, text: &str) -> Vec<(usize, usize, usize, String)> {
        // 返回 (start, end, spec_index, token)
        if text.is_empty() || self.specs.is_empty() {
            return Vec::new();
        }
        let mut raw: Vec<(usize, usize, i32, usize, String)> = Vec::new();
        for (idx, spec) in self.specs.iter().enumerate() {
            let mut offset = 0usize;
            while offset < text.len() {
                let Some(caps) = spec.rx.captures(&text[offset..]) else {
                    break;
                };
                let (s_rel, e_rel, token) = if spec.group == 0 {
                    let Some(m) = caps.get(0) else { break };
                    (m.start(), m.end(), m.as_str().to_string())
                } else {
                    let Some(m) = caps.get(spec.group) else {
                        // 该组不存在时前进一位避免死循环
                        offset += text[offset..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                        continue;
                    };
                    (m.start(), m.end(), m.as_str().to_string())
                };
                if s_rel >= e_rel {
                    offset += text[offset..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    continue;
                }
                let s = offset + s_rel;
                let e = offset + e_rel;
                let rule = &spec.rule;
                if self.ignore_words.contains(&token) {
                    offset = offset + e_rel;
                    continue;
                }
                if !rule.context_words.is_empty() {
                    let window = context_window(text, s, e, rule.context_chars.max(1));
                    if !rule.context_words.iter().any(|w| !w.is_empty() && window.contains(w)) {
                        offset = offset + e_rel;
                        continue;
                    }
                }
                if !passes_validators(rule, &token) {
                    offset = offset + e_rel;
                    continue;
                }
                raw.push((s, e, rule.priority, idx, token));
                offset = offset + e_rel;
            }
        }
        if raw.is_empty() {
            return Vec::new();
        }
        // 起点升序，优先级降序，同起点更长优先
        raw.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| (b.1 - b.0).cmp(&(a.1 - a.0)))
        });
        let mut chosen = Vec::new();
        let mut cur_end = 0usize;
        for (s, e, _, idx, token) in raw {
            if s >= cur_end {
                cur_end = e;
                chosen.push((s, e, idx, token));
            }
        }
        chosen
    }

    pub fn apply_with_fallback<F>(&self, text: &str, fallback: Option<F>) -> String
    where
        F: Fn(&str) -> String,
    {
        let matches = self.find_matches(text);
        if matches.is_empty() {
            return match fallback {
                Some(f) => f(text),
                None => text.to_string(),
            };
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (s, e, idx, val) in matches {
            if s > last {
                let gap = &text[last..s];
                if let Some(ref f) = fallback {
                    out.push_str(&f(gap));
                } else {
                    out.push_str(gap);
                }
            }
            let rule = &self.specs[idx].rule;
            out.push_str(&self.replacement_for(rule, &val));
            last = e;
        }
        if last < text.len() {
            let gap = &text[last..];
            if let Some(ref f) = fallback {
                out.push_str(&f(gap));
            } else {
                out.push_str(gap);
            }
        }
        out
    }

    pub fn count_with_fallback<F>(&self, text: &str, fallback: Option<F>) -> usize
    where
        F: Fn(&str) -> usize,
    {
        let matches = self.find_matches(text);
        if matches.is_empty() {
            return match fallback {
                Some(f) => f(text),
                None => 0,
            };
        }
        let mut hits = 0;
        let mut last = 0;
        for (s, e, _, _) in matches {
            if s > last {
                if let Some(ref f) = fallback {
                    hits += f(&text[last..s]);
                }
            }
            hits += 1;
            last = e;
        }
        if last < text.len() {
            if let Some(ref f) = fallback {
                hits += f(&text[last..]);
            }
        }
        hits
    }

    /// 审阅用：返回文本中命中的规则明细（不替换）。
    pub fn discover(&self, text: &str) -> Vec<(String, String)> {
        self.find_matches(text)
            .into_iter()
            .map(|(_, _, idx, token)| {
                let rule = &self.specs[idx].rule;
                let label = if rule.label.is_empty() {
                    rule.id.clone()
                } else {
                    rule.label.clone()
                };
                (label, token)
            })
            .collect()
    }

    pub fn key_map(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().code_to_val.clone()
    }

    /// 测试规则：返回一段文本的命中明细（不写入状态/还原映射）。
    pub fn test_matches(&self, text: &str) -> Vec<serde_json::Value> {
        self.find_matches(text)
            .into_iter()
            .map(|(s, e, idx, token)| {
                let rule = &self.specs[idx].rule;
                let replacement = match rule.action.kind.as_str() {
                    "remove" => String::new(),
                    "placeholder" => rule.action.replacement.replace("{value}", &token),
                    "mask" => mask_value(&token, &rule.action),
                    _ => {
                        let prefix = if rule.prefix.is_empty() {
                            self.placeholder.default_prefix.as_str()
                        } else {
                            rule.prefix.as_str()
                        };
                        format!("{}{}...", prefix, "")
                            .replace("...", &format_code(&self.placeholder.code_template, prefix, 1))
                    }
                };
                serde_json::json!({
                    "rule_id": rule.id,
                    "label": rule.label,
                    "start": s,
                    "end": e,
                    "text": token,
                    "replacement": replacement,
                    "action": rule.action.kind,
                    "reversible": rule.action.reversible,
                })
            })
            .collect()
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct KeyFilePayload {
    version: u32,
    #[serde(rename = "type")]
    kind: String,
    created_at: String,
    meta: serde_json::Value,
    count: usize,
    key_map: HashMap<String, String>,
}

pub fn save_key_file(
    path: &Path,
    key_map: &HashMap<String, String>,
    source: &str,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let payload = KeyFilePayload {
        version: 1,
        kind: "desensitize_restore_key".to_string(),
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        meta: serde_json::json!({ "source": source, "level": 1 }),
        count: key_map.len(),
        key_map: key_map.clone(),
    };
    let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("保存还原钥匙失败: {}", e))
}

pub fn load_key_file(path: &Path) -> Result<HashMap<String, String>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取还原钥匙失败: {}", e))?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("还原钥匙 JSON 格式错误: {}", e))?;
    let map_obj = val
        .get("key_map")
        .and_then(|v| v.as_object())
        .or_else(|| val.as_object())
        .ok_or_else(|| "还原钥匙格式无效".to_string())?;
    let mut out = HashMap::new();
    for (k, v) in map_obj {
        if let Some(s) = v.as_str() {
            out.insert(k.clone(), s.to_string());
        }
    }
    Ok(out)
}

pub fn build_restore_engine(key_map: &HashMap<String, String>) -> Engine {
    let rules: Vec<Rule> = key_map
        .iter()
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .map(|(k, v)| Rule {
            alias: k.clone(),
            code: v.clone(),
        })
        .collect();
    Engine::new(rules, None, None)
}
