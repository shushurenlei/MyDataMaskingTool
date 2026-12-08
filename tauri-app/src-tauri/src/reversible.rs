use crate::engine::Engine;
use crate::mapping::Rule;
use chrono::Local;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

// 注意：Rust regex 不支持 lookbehind，改用边界匹配后取子组
const BUILTINS: &[(&str, &str, &str)] = &[
    (
        "id_card",
        "证件_",
        r"(?:^|[^0-9])([1-9]\d{5}(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3}[0-9Xx])(?:[^0-9]|$)",
    ),
    (
        "bank_card",
        "账号_",
        r"(?:^|[^0-9])(\d{12,25})(?:[^0-9]|$)",
    ),
    (
        "phone",
        "手机_",
        r"(?:^|[^0-9])(1[3-9]\d{9})(?:[^0-9]|$)",
    ),
    (
        "email",
        "邮箱_",
        r"([A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,})",
    ),
];

struct SensitiveState {
    val_to_code: HashMap<(String, String), String>,
    code_to_val: HashMap<String, String>,
    seqs: HashMap<String, usize>,
}

pub struct SensitiveMasker {
    specs: Vec<(Regex, String, bool)>, // (regex, prefix, use_group_1)
    state: Mutex<SensitiveState>,
}

impl SensitiveMasker {
    pub fn new(enabled_builtins: Option<Vec<String>>, custom_fields: Vec<String>) -> Self {
        let enabled: HashSet<String> = match enabled_builtins {
            Some(list) => list.into_iter().collect(),
            None => BUILTINS.iter().map(|(k, _, _)| (*k).to_string()).collect(),
        };

        let mut specs = Vec::new();
        for kw in custom_fields {
            let trimmed = kw.trim();
            if !trimmed.is_empty() {
                if let Ok(rx) = Regex::new(&regex::escape(trimmed)) {
                    specs.push((rx, "字段_".to_string(), false));
                }
            }
        }
        for (key, prefix, pat) in BUILTINS {
            if enabled.contains(*key) {
                if let Ok(rx) = Regex::new(pat) {
                    specs.push((rx, (*prefix).to_string(), true));
                }
            }
        }

        Self {
            specs,
            state: Mutex::new(SensitiveState {
                val_to_code: HashMap::new(),
                code_to_val: HashMap::new(),
                seqs: HashMap::new(),
            }),
        }
    }

    pub fn code_for(&self, value: &str, prefix: &str) -> String {
        let mut st = self.state.lock().unwrap();
        let key = (prefix.to_string(), value.to_string());
        if let Some(c) = st.val_to_code.get(&key) {
            return c.clone();
        }
        let n = *st.seqs.get(prefix).unwrap_or(&0) + 1;
        st.seqs.insert(prefix.to_string(), n);
        let code = format!("{}{:03}", prefix, n);
        st.val_to_code.insert(key, code.clone());
        st.code_to_val.insert(code.clone(), value.to_string());
        code
    }

    pub fn mask_last4(&self, value: &str, prefix: &str) -> String {
        let chars: Vec<char> = value.chars().collect();
        let tail: String = if chars.len() >= 4 {
            chars[chars.len() - 4..].iter().collect()
        } else {
            value.to_string()
        };
        let code = self.code_for(value, prefix);
        let display = format!("{}(尾号{})", code, tail);
        self.state
            .lock()
            .unwrap()
            .code_to_val
            .insert(display.clone(), value.to_string());
        display
    }

    fn find_matches(&self, text: &str) -> Vec<(usize, usize, String, String)> {
        if text.is_empty() || self.specs.is_empty() {
            return Vec::new();
        }
        let mut raw = Vec::new();
        for (rx, prefix, use_g1) in &self.specs {
            let mut offset = 0;
            while offset < text.len() {
                if *use_g1 {
                    let Some(caps) = rx.captures(&text[offset..]) else {
                        break;
                    };
                    if let Some(m) = caps.get(1) {
                        let s = offset + m.start();
                        let e = offset + m.end();
                        if s < e {
                            raw.push((s, e, prefix.clone(), m.as_str().to_string()));
                            offset = e;
                            continue;
                        }
                    }
                    break;
                } else {
                    let Some(m) = rx.find(&text[offset..]) else {
                        break;
                    };
                    let s = offset + m.start();
                    let e = offset + m.end();
                    if s < e {
                        raw.push((s, e, prefix.clone(), m.as_str().to_string()));
                        offset = e;
                    } else {
                        break;
                    }
                }
            }
        }
        if raw.is_empty() {
            return Vec::new();
        }
        raw.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| (b.1 - b.0).cmp(&(a.1 - a.0))));
        let mut chosen = Vec::new();
        let mut cur_end = 0;
        for item in raw {
            if item.0 >= cur_end {
                cur_end = item.1;
                chosen.push(item);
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
        for (s, e, prefix, val) in matches {
            if s > last {
                let gap = &text[last..s];
                if let Some(ref f) = fallback {
                    out.push_str(&f(gap));
                } else {
                    out.push_str(gap);
                }
            }
            out.push_str(&self.code_for(&val, &prefix));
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

    pub fn key_map(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().code_to_val.clone()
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
