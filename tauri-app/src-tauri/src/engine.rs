use crate::mapping::Rule;
use crate::ner::NameMasker;
use crate::reversible::SensitiveMasker;
use regex::{Regex, RegexBuilder};
use std::collections::HashMap;

pub struct Engine {
    code_map: HashMap<String, String>,
    rule_key_map: HashMap<String, String>,
    re: Option<Regex>,
    pairs: Vec<(String, String)>,
    pub sensitive_masker: Option<SensitiveMasker>,
    pub name_masker: Option<NameMasker>,
    pub column_rules: HashMap<String, String>,
}

impl Engine {
    pub fn new(
        mut rules: Vec<Rule>,
        sensitive_masker: Option<SensitiveMasker>,
        name_masker: Option<NameMasker>,
    ) -> Self {
        // 长串优先（按字符数降序）
        rules.sort_by(|a, b| {
            b.alias
                .chars()
                .count()
                .cmp(&a.alias.chars().count())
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
            let lower = r.alias.to_lowercase();
            if !code_map.contains_key(&lower) {
                code_map.insert(lower, r.code.clone());
                rule_key_map
                    .entry(r.code.clone())
                    .or_insert_with(|| r.alias.clone());
                parts.push(regex::escape(&r.alias));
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
            let lower = m.as_str().to_lowercase();
            if let Some(code) = self.code_map.get(&lower) {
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
            hits += 1;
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
