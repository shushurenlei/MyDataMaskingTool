"""别名→代号替换引擎。

核心正确性保证：
1. 长串优先：规则按 alias 长度降序入正则交替，长串在前优先命中
   （避免 "某某科技深圳分公司" 被 "某某" 短名拆断）。
2. 大小写不敏感：re.IGNORECASE；代号映射按 alias.lower() 查询，
   避免文档大小写与原始 alias 不同时查不到。
3. 不二次误命中：re.sub 单遍扫描原文，不回扫已替换文本，
   代号即使含某 alias 子串也不会被再次替换。
"""
import re


class Engine:
    def __init__(self, rules):
        """rules: 可迭代的 dict，每项含 'alias' 与 'code'。"""
        # 按长度降序，保证正则交替里长串在前
        ordered = sorted(rules, key=lambda r: (-len(r['alias']), r['alias']))
        # lower -> code，大小写不敏感查询
        self._code_map = {}
        for r in ordered:
            key = r['alias'].lower()
            if key not in self._code_map:
                self._code_map[key] = r['code']
        alt = '|'.join(re.escape(r['alias']) for r in ordered)
        self._re = re.compile(alt, re.IGNORECASE) if alt else None
        self._pairs = [(r['alias'], r['code']) for r in ordered]

    def iter_pairs(self):
        """返回 [(alias, code)]，按长度降序，供 PDF 等需逐项定位的场景。"""
        return list(self._pairs)

    def apply(self, text):
        """对文本做脱敏替换，返回替换后的文本。"""
        if not text or self._re is None:
            return text
        return self._re.sub(lambda m: self._code_map[m.group().lower()], text)

    def hit_count(self, text):
        """统计命中的别名数（仅用于日志，不替换）。"""
        if not text or self._re is None:
            return 0
        return len(self._re.findall(text))
