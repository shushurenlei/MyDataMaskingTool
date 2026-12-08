"""别名→代号替换引擎。

核心正确性保证：
1. 长串优先：规则按 alias 长度降序入正则交替，长串在前优先命中
   （避免 "某某科技深圳分公司" 被 "某某" 短名拆断）。
2. 大小写不敏感：re.IGNORECASE；代号映射按 alias.lower() 查询，
   避免文档大小写与原始 alias 不同时查不到。
3. 不二次误命中：re.sub 单遍扫描原文，不回扫已替换文本，
   代号即使含某 alias 子串也不会被再次替换。
4. 分级扩展：仅对未命中映射表的文本间隙依次执行高敏正则（一级）与
   离线人名 NER（一/二级），既保证映射表绝对优先，又避免代号被二次误判。
"""
import re


class Engine:
    def __init__(self, rules, sensitive_masker=None, name_masker=None):
        """rules: 可迭代的 dict，每项含 'alias' 与 'code'。"""
        # 按长度降序，保证正则交替里长串在前
        ordered = sorted(rules, key=lambda r: (-len(r['alias']), r['alias']))
        # lower -> code，大小写不敏感查询
        self._code_map = {}
        self._rule_key_map = {}
        for r in ordered:
            key = r['alias'].lower()
            if key not in self._code_map:
                self._code_map[key] = r['code']
                # 记录代表原值（长串优先，便于一级保密还原钥匙反查）
                if r['code'] not in self._rule_key_map:
                    self._rule_key_map[r['code']] = r['alias']
        alt = '|'.join(re.escape(r['alias']) for r in ordered)
        self._re = re.compile(alt, re.IGNORECASE) if alt else None
        self._pairs = [(r['alias'], r['code']) for r in ordered]
        self._sensitive_masker = sensitive_masker
        self._name_masker = name_masker

    def iter_pairs(self):
        """返回 [(alias, code)]，按长度降序，供 PDF 等需逐项定位的场景。"""
        return list(self._pairs)

    def _apply_gaps(self, text):
        """对未命中规则表的文本间隙依次执行高敏正则与人名 NER。"""
        if not text:
            return text
        if self._sensitive_masker is not None and self._name_masker is not None:
            return self._sensitive_masker.apply_with_fallback(
                text, self._name_masker.apply)
        if self._sensitive_masker is not None:
            return self._sensitive_masker.apply(text)
        if self._name_masker is not None:
            return self._name_masker.apply(text)
        return text

    def _count_gaps(self, text):
        if not text:
            return 0
        if self._sensitive_masker is not None and self._name_masker is not None:
            return self._sensitive_masker.count_with_fallback(
                text, self._name_masker.hit_count)
        if self._sensitive_masker is not None:
            return self._sensitive_masker.hit_count(text)
        if self._name_masker is not None:
            return self._name_masker.hit_count(text)
        return 0

    def apply(self, text):
        """对文本做脱敏替换，返回替换后的文本。"""
        if not text:
            return text
        if self._re is None:
            return self._apply_gaps(text)
        if self._sensitive_masker is None and self._name_masker is None:
            return self._re.sub(lambda m: self._code_map[m.group().lower()], text)

        out = []
        last = 0
        for m in self._re.finditer(text):
            if m.start() > last:
                out.append(self._apply_gaps(text[last:m.start()]))
            out.append(self._code_map[m.group().lower()])
            last = m.end()
        if last < len(text):
            out.append(self._apply_gaps(text[last:]))
        return ''.join(out)

    def hit_count(self, text):
        """统计命中的敏感项数（仅用于日志，不替换）。"""
        if not text:
            return 0
        if self._re is None:
            return self._count_gaps(text)
        if self._sensitive_masker is None and self._name_masker is None:
            return len(self._re.findall(text))

        hits = 0
        last = 0
        for m in self._re.finditer(text):
            if m.start() > last:
                hits += self._count_gaps(text[last:m.start()])
            hits += 1
            last = m.end()
        if last < len(text):
            hits += self._count_gaps(text[last:])
        return hits

    def export_key_map(self):
        """导出本引擎产生的 {代号: 原值} 还原映射。"""
        merged = dict(self._rule_key_map)
        if self._sensitive_masker is not None:
            merged.update(self._sensitive_masker.key_map())
        if self._name_masker is not None:
            merged.update(self._name_masker.key_map())
        return merged
