use crate::mapping::Rule;
use crate::ner::NameMasker;
use crate::reversible::SensitiveMasker;
use regex::{Regex, RegexBuilder};
use std::collections::HashMap;

fn is_hws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{3000}')
}

/// 标准化规则别名键：小写、全半角括号归一、水平空白折叠为单空格、去除括号相邻与首尾空格。
pub fn normalize_alias_key(s: &str) -> String {
    let lowered = s.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut pending_space = false;

    for ch in lowered.chars() {
        let mapped = match ch {
            '（' => '(',
            '）' => ')',
            c if is_hws(c) => {
                pending_space = true;
                continue;
            }
            c => c,
        };
        if mapped == '(' || mapped == ')' {
            pending_space = false;
            out.push(mapped);
        } else {
            if pending_space && !out.is_empty() && !out.ends_with('(') && !out.ends_with(')') {
                out.push(' ');
            }
            pending_space = false;
            out.push(mapped);
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PatTok {
    OpenParen,
    CloseParen,
    Space,
    Char(char),
}

/// 构建容忍全半角括号与多余水平空格的正则片段，不吞噬别名首尾外部空白。
pub fn build_flexible_pattern(alias: &str) -> String {
    let mut raw: Vec<PatTok> = Vec::new();
    for ch in alias.trim_matches(is_hws).chars() {
        let tok = match ch {
            '(' | '（' => PatTok::OpenParen,
            ')' | '）' => PatTok::CloseParen,
            c if is_hws(c) => PatTok::Space,
            c => PatTok::Char(c),
        };
        if tok == PatTok::Space && raw.last() == Some(&PatTok::Space) {
            continue;
        }
        raw.push(tok);
    }

    // 紧邻括号的空格由括号两侧可选空白统一覆盖
    let mut tokens: Vec<PatTok> = Vec::with_capacity(raw.len());
    for i in 0..raw.len() {
        if raw[i] == PatTok::Space {
            let prev_paren = i > 0 && matches!(raw[i - 1], PatTok::OpenParen | PatTok::CloseParen);
            let next_paren =
                i + 1 < raw.len() && matches!(raw[i + 1], PatTok::OpenParen | PatTok::CloseParen);
            if prev_paren || next_paren {
                continue;
            }
        }
        tokens.push(raw[i]);
    }

    const OPT_WS: &str = r"[ \t\u{3000}]*";
    const REQ_WS: &str = r"[ \t\u{3000}]+";

    let mut out = String::new();
    let mut ended_with_opt_ws = false;
    let len = tokens.len();

    for (i, tok) in tokens.iter().enumerate() {
        let is_first = i == 0;
        let is_last = i + 1 == len;
        match *tok {
            PatTok::OpenParen => {
                if !is_first && !ended_with_opt_ws {
                    out.push_str(OPT_WS);
                }
                out.push_str(r"[\(（]");
                if !is_last {
                    out.push_str(OPT_WS);
                    ended_with_opt_ws = true;
                } else {
                    ended_with_opt_ws = false;
                }
            }
            PatTok::CloseParen => {
                if !is_first && !ended_with_opt_ws {
                    out.push_str(OPT_WS);
                }
                out.push_str(r"[\)）]");
                if !is_last {
                    out.push_str(OPT_WS);
                    ended_with_opt_ws = true;
                } else {
                    ended_with_opt_ws = false;
                }
            }
            PatTok::Space => {
                out.push_str(REQ_WS);
                ended_with_opt_ws = false;
            }
            PatTok::Char(c) => {
                out.push_str(&regex::escape(&c.to_string()));
                ended_with_opt_ws = false;
            }
        }
    }
    out
}

pub struct Engine {
    code_map: HashMap<String, String>,
    rule_key_map: HashMap<String, String>,
    re: Option<Regex>,
    pairs: Vec<(String, String)>,
    pub sensitive_masker: Option<SensitiveMasker>,
    pub name_masker: Option<NameMasker>,
    pub column_rules: HashMap<String, String>,
    /// 是否清理 docx/xlsx/pptx 元数据（作者、公司、标题等）。
    pub strip_metadata: bool,
    /// 忽略词：命中占位符规则时不替换（用于审阅阶段取消误报）。
    pub ignore_tokens: std::collections::HashSet<String>,
}

impl Engine {
    pub fn new(
        mut rules: Vec<Rule>,
        sensitive_masker: Option<SensitiveMasker>,
        name_masker: Option<NameMasker>,
    ) -> Self {
        // 长串优先（按标准化后的字符数降序）
        rules.sort_by(|a, b| {
            normalize_alias_key(&b.alias)
                .chars()
                .count()
                .cmp(&normalize_alias_key(&a.alias).chars().count())
                .then_with(|| a.alias.cmp(&b.alias))
        });

        let mut code_map = HashMap::new();
        let mut rule_key_map = HashMap::new();
        let mut parts = Vec::new();
        let mut pairs = Vec::new();

        for r in rules {
            if r.alias.is_empty() || r.code.is_empty() {
                continue;
            }
            let norm_key = normalize_alias_key(&r.alias);
            if norm_key.is_empty() {
                continue;
            }
            if !code_map.contains_key(&norm_key) {
                let pat = build_flexible_pattern(&r.alias);
                if pat.is_empty() {
                    continue;
                }
                code_map.insert(norm_key, r.code.clone());
                rule_key_map
                    .entry(r.code.clone())
                    .or_insert_with(|| r.alias.clone());
                parts.push(pat);
                pairs.push((r.alias, r.code));
            }
        }

        let re = if parts.is_empty() {
            None
        } else {
            RegexBuilder::new(&parts.join("|"))
                .case_insensitive(true)
                .size_limit(64 * 1024 * 1024)
                .build()
                .ok()
        };

        Self {
            code_map,
            rule_key_map,
            re,
            pairs,
            sensitive_masker,
            name_masker,
            column_rules: HashMap::new(),
            strip_metadata: false,
            ignore_tokens: std::collections::HashSet::new(),
        }
    }

    pub fn iter_pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    fn apply_gaps(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        match (&self.sensitive_masker, &self.name_masker) {
            (Some(sm), Some(nm)) => sm.apply_with_fallback(text, Some(|g: &str| nm.apply(g))),
            (Some(sm), None) => sm.apply_with_fallback::<fn(&str) -> String>(text, None),
            (None, Some(nm)) => nm.apply(text),
            (None, None) => text.to_string(),
        }
    }

    fn count_gaps(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        match (&self.sensitive_masker, &self.name_masker) {
            (Some(sm), Some(nm)) => sm.count_with_fallback(text, Some(|g: &str| nm.hit_count(g))),
            (Some(sm), None) => sm.count_with_fallback::<fn(&str) -> usize>(text, None),
            (None, Some(nm)) => nm.hit_count(text),
            (None, None) => 0,
        }
    }

    pub fn apply(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let Some(ref re) = self.re else {
            return self.apply_gaps(text);
        };
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for m in re.find_iter(text) {
            if m.start() > last {
                out.push_str(&self.apply_gaps(&text[last..m.start()]));
            }
            if self.ignore_tokens.contains(m.as_str()) {
                out.push_str(m.as_str());
            } else if let Some(code) = self.code_map.get(&normalize_alias_key(m.as_str())) {
                out.push_str(code);
            } else {
                out.push_str(m.as_str());
            }
            last = m.end();
        }
        if last < text.len() {
            out.push_str(&self.apply_gaps(&text[last..]));
        }
        out
    }

    /// 审阅用：返回本引擎在该文本上命中的条目 [(类型, 原值)]，不替换、不写入状态。
    pub fn discover(&self, text: &str) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        if let Some(ref re) = self.re {
            for m in re.find_iter(text) {
                if !self.ignore_tokens.contains(m.as_str()) {
                    found.push(("映射规则".to_string(), m.as_str().to_string()));
                }
            }
        }
        if let Some(ref sm) = self.sensitive_masker {
            found.extend(sm.discover(text));
        }
        if let Some(ref nm) = self.name_masker {
            for n in nm.discover(text) {
                found.push(("人名".to_string(), n));
            }
        }
        found
    }

    pub fn hit_count(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        let Some(ref re) = self.re else {
            return self.count_gaps(text);
        };
        let mut hits = 0;
        let mut last = 0;
        for m in re.find_iter(text) {
            if m.start() > last {
                hits += self.count_gaps(&text[last..m.start()]);
            }
            if !self.ignore_tokens.contains(m.as_str()) {
                hits += 1;
            }
            last = m.end();
        }
        if last < text.len() {
            hits += self.count_gaps(&text[last..]);
        }
        hits
    }

    pub fn export_key_map(&self) -> HashMap<String, String> {
        let mut merged = self.rule_key_map.clone();
        if let Some(ref sm) = self.sensitive_masker {
            merged.extend(sm.key_map());
        }
        if let Some(ref nm) = self.name_masker {
            merged.extend(nm.key_map());
        }
        merged
    }
}
