"""一级保密：高敏字段可逆脱敏、自定义规则、还原钥匙读写与一键还原引擎。"""
import json
import re
from datetime import datetime

from .engine import Engine

# 内置高敏正则：(内部key, 标签前缀, 默认正则)
BUILTIN_PATTERNS = (
    ('id_card', '证件_',
     r'(?<!\d)[1-9]\d{5}(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3}[\dXx](?!\d)'),
    ('bank_card', '账号_', r'(?<!\d)\d{12,25}(?!\d)'),
    ('phone', '手机_', r'(?<!\d)1[3-9]\d{9}(?!\d)'),
    ('email', '邮箱_', r'[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}'),
)


class SensitiveMasker:
    """一级保密高敏字段识别与可逆代号映射器（支持内置正则 + 自定义字段）。"""

    def __init__(self, enabled_builtins=None, custom_fields=None):
        """
        enabled_builtins: Iterable[str]，如 ('id_card', 'bank_card', 'phone', 'email')；
                          为 None 时默认全部启用。
        custom_fields: 可迭代的自定义字段，每项可为字符串（关键词）或
                       dict {'label': '客户_', 'pattern': '...', 'is_regex': bool}。
        """
        if enabled_builtins is None:
            enabled = {k for k, _, _ in BUILTIN_PATTERNS}
        else:
            enabled = set(enabled_builtins)

        self._specs = []   # [(compiled_re, prefix)]
        for idx, item in enumerate(custom_fields or ()):
            if isinstance(item, str):
                kw = item.strip()
                if kw:
                    self._specs.append((re.compile(re.escape(kw)), '字段_'))
            elif isinstance(item, dict):
                pat = (item.get('pattern') or '').strip()
                if not pat:
                    continue
                prefix = (item.get('label') or '字段_').strip() or '字段_'
                if not prefix.endswith('_'):
                    prefix += '_'
                try:
                    rx = re.compile(pat if item.get('is_regex') else re.escape(pat))
                except re.error:
                    continue
                self._specs.append((rx, prefix))

        for key, prefix, pat in BUILTIN_PATTERNS:
            if key in enabled:
                self._specs.append((re.compile(pat), prefix))

        self._val_to_code = {}
        self._code_to_val = {}
        self._seqs = {}

    def code_for(self, value, prefix='字段_'):
        """为同一原值分配确定性的可还原代号（同批内同值同码）。"""
        key = (prefix, value)
        if key not in self._val_to_code:
            n = self._seqs.get(prefix, 0) + 1
            self._seqs[prefix] = n
            code = f'{prefix}{n:03d}'
            self._val_to_code[key] = code
            self._code_to_val[code] = value
        return self._val_to_code[key]

    def mask_last4(self, value, prefix='账号_'):
        """保留后4位的可逆代号：如 账号_001(尾号1234)。"""
        s = str(value)
        tail = s[-4:] if len(s) >= 4 else s
        code = self.code_for(s, prefix=prefix)
        # 单独把带尾号的展示文本也登记为同一原值的还原键
        display = f'{code}(尾号{tail})'
        self._code_to_val[display] = s
        return display

    def _find_matches(self, text):
        """在 text 中按左起优先、长串优先找不重叠命中 [(start, end, prefix, val)]。"""
        if not text or not self._specs:
            return []
        raw = []
        for rx, prefix in self._specs:
            for m in rx.finditer(text):
                if m.start() < m.end():
                    raw.append((m.start(), m.end(), prefix, m.group()))
        if not raw:
            return []
        # 起始位置升序，同起点更长优先
        raw.sort(key=lambda x: (x[0], -(x[1] - x[0])))
        chosen = []
        cur_end = 0
        for s, e, prefix, val in raw:
            if s >= cur_end:
                chosen.append((s, e, prefix, val))
                cur_end = e
        return chosen

    def apply(self, text):
        return self.apply_with_fallback(text, None)

    def apply_with_fallback(self, text, fallback_fn):
        if not text:
            return text
        matches = self._find_matches(text)
        if not matches:
            return fallback_fn(text) if fallback_fn else text
        out = []
        last = 0
        for s, e, prefix, val in matches:
            if s > last:
                gap = text[last:s]
                out.append(fallback_fn(gap) if fallback_fn else gap)
            out.append(self.code_for(val, prefix=prefix))
            last = e
        if last < len(text):
            gap = text[last:]
            out.append(fallback_fn(gap) if fallback_fn else gap)
        return ''.join(out)

    def hit_count(self, text):
        return self.count_with_fallback(text, None)

    def count_with_fallback(self, text, fallback_count_fn):
        if not text:
            return 0
        matches = self._find_matches(text)
        if not matches:
            return fallback_count_fn(text) if fallback_count_fn else 0
        hits = 0
        last = 0
        for s, e, _, _ in matches:
            if s > last and fallback_count_fn:
                hits += fallback_count_fn(text[last:s])
            hits += 1
            last = e
        if last < len(text) and fallback_count_fn:
            hits += fallback_count_fn(text[last:])
        return hits

    def key_map(self):
        return dict(self._code_to_val)


def save_key_file(path, key_map, meta=None):
    """保存一级保密还原钥匙 JSON 文件。"""
    payload = {
        'version': 1,
        'type': 'desensitize_restore_key',
        'created_at': datetime.now().strftime('%Y-%m-%d %H:%M:%S'),
        'meta': meta or {},
        'count': len(key_map),
        'key_map': key_map,
    }
    with open(path, 'w', encoding='utf-8') as f:
        json.dump(payload, f, ensure_ascii=False, indent=2)


def load_key_file(path):
    """读取还原钥匙 JSON，返回 {代号: 原值}。"""
    with open(path, encoding='utf-8') as f:
        data = json.load(f)
    if isinstance(data, dict) and isinstance(data.get('key_map'), dict):
        return {str(k): str(v) for k, v in data['key_map'].items()}
    if isinstance(data, dict):
        return {str(k): str(v) for k, v in data.items()}
    raise ValueError('还原钥匙格式无效')


def build_restore_engine(key_map):
    """根据 {代号: 原值} 构造单遍长串优先的还原引擎。"""
    rules = [{'alias': code, 'code': orig}
             for code, orig in (key_map or {}).items()
             if code and orig]
    return Engine(rules)
