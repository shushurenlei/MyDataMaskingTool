"""映射规则加载与转换。

数据模型：三类待脱敏内容各用一张表，互不混淆
（早期把银行账号、地址、人名都塞进公司表，混排后根本看不出哪行是什么）。

  公司映射 companies/rows  序号|公司名称|公司简称|代号|备注
     别名 = 公司名称整体 + 公司简称按 "/" 拆分
  银行账户 banks           序号|银行账号|开户行|代号|备注
     别名 = 银行账号（开户行只是对照信息，不参与替换）
  其他信息 others          序号|内容|类型|代号|备注
     别名 = 内容（类型为「地址/法定代表人/电话」，仅供参考）

引擎内部仍用扁平的 [{alias, code}]，由 rows_to_engine_rules 展开三张表。

泛称消歧表（pan_alias_code）同样放在配置文件里，不硬编码在代码中：
映射表是敏感业务数据，源码需要能脱离真实数据独立分发。
"""
import json

# GUI 展示列：(内部key, 中文列名, 宽度)
COMPANY_COLUMNS = (
    ('seq', '序号', 50),
    ('full', '公司名称', 320),
    ('short', '公司简称', 200),
    ('code', '代号', 90),
    ('note', '备注', 160),
)
BANK_COLUMNS = (
    ('seq', '序号', 50),
    ('account', '银行账号', 260),
    ('bank', '开户行', 300),
    ('code', '代号', 90),
    ('note', '备注', 160),
)
OTHER_COLUMNS = (
    ('seq', '序号', 50),
    ('text', '内容', 420),
    ('kind', '类型', 110),
    ('code', '代号', 90),
    ('note', '备注', 160),
)
# 兼容旧名（v3 及以前只有一张公司表）
GUI_COLUMNS = COMPANY_COLUMNS

TABLES = ('rows', 'banks', 'others')


def _read_json(path):
    with open(path, encoding='utf-8') as f:
        return json.load(f)


def load_table(path, key):
    """读取指定表；缺失时返回空列表（老配置没有 banks/others 属正常）。"""
    try:
        data = _read_json(path)
    except Exception:
        return []
    if key == 'rows' and 'rows' not in data:
        # 兼容最早的扁平格式 {rules:[{alias,code}]}
        return [{'seq': '', 'full': r.get('alias', ''), 'short': '',
                 'code': r.get('code', ''), 'note': ''}
                for r in data.get('rules', [])]
    return [dict(r) for r in (data.get(key) or [])]


def load_rows(path):
    """公司映射表（历史命名，等价于 load_table(path, 'rows')）。"""
    return load_table(path, 'rows')


def load_pan_alias_code(path):
    """读取配置里的「泛称 → 代表代号」表。

    有些简称是集团泛称，横跨多行、对应多个代号，光看别名无法唯一确定归属，
    需要人工指定代表代号。配置里没有该字段时返回空表，
    此时 rows_to_engine_rules 退回「取首次出现的代号」。
    """
    try:
        pan = _read_json(path).get('pan_alias_code')
    except Exception:
        return {}
    return dict(pan) if isinstance(pan, dict) else {}


def _company_aliases(row):
    """公司行：公司名称整体 + 公司简称按 '/' 拆分。"""
    res = []
    full = (row.get('full') or '').strip()
    if full:
        res.append(full)
    for s in (row.get('short') or '').split('/'):
        if s.strip():
            res.append(s.strip())
    return res


def _aliases_of(row, key):
    """按表类型取别名：公司行特殊（还要拆简称），其余整串即可。"""
    if key == 'rows':
        return _company_aliases(row)
    field = 'account' if key == 'banks' else 'text'
    val = (row.get(field) or '').strip()
    return [val] if val else []


def rows_to_engine_rules(rows, pan_alias_code=None, banks=None, others=None):
    """把三类映射表展开为引擎用的 [{alias, code}]，并对泛称消歧。

    pan_alias_code: {泛称: 代表代号}。同一别名多行出现且代号不同时：
      - 若在 pan_alias_code 中，取其代表代号；
      - 否则取首次出现的代号。
    代号为空的行不产生规则。
    """
    pan = pan_alias_code or {}
    alias_codes = {}      # alias -> [code, ...]（按表顺序）
    order = []
    for key, table in (('rows', rows), ('banks', banks), ('others', others)):
        for r in (table or []):
            code = (r.get('code') or '').strip()
            if not code:
                continue
            for a in _aliases_of(r, key):
                if a not in alias_codes:
                    alias_codes[a] = []
                    order.append(a)
                alias_codes[a].append(code)
    out = []
    for alias in order:
        unique = list(dict.fromkeys(alias_codes[alias]))
        if len(unique) == 1:
            code = unique[0]
        elif alias in pan:
            code = pan[alias]
        else:
            code = unique[0]
        out.append({'alias': alias, 'code': code})
    return out


def load_config(path):
    """一次性读完整个配置，返回 (tables, pan)。

    tables = {'rows': [...], 'banks': [...], 'others': [...]}
    """
    return ({k: load_table(path, k) for k in TABLES}, load_pan_alias_code(path))


def rules_for_level(tables, pan_alias_code=None, level=2):
    """按保密等级展开规则：
    - level 3（三级）：仅替换公司主体名（rows），不替换银行账号及其他信息
    - level 1/2（一/二级）：全部三类映射表
    """
    rows = tables.get('rows') or []
    if int(level) == 3:
        return rows_to_engine_rules(rows, pan_alias_code)
    return rows_to_engine_rules(
        rows, pan_alias_code, tables.get('banks'), tables.get('others'))


def load_rules(path, level=2):
    """引擎用：加载并按保密等级展开为 [{alias, code}]。"""
    tables, pan = load_config(path)
    return rules_for_level(tables, pan, level=level)
