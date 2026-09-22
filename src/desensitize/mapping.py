"""映射规则加载与转换。

数据模型：映射表为行结构，每行一个公司实体，含 5 列
（序号 seq / 公司名称 full / 公司简称 short / 代号 code / 备注 note）。
引擎内部仍用扁平的 [{alias, code}]，由 rows_to_engine_rules 从行结构展开：
  - 公司名称(full) 整体作为一个别名
  - 公司简称(short) 按 "/" 拆分为多个别名
  - 以上别名全部映射到该行代号(code)

泛称消歧表（pan_alias_code）同样放在配置文件里，不硬编码在代码中：
映射表是敏感业务数据，源码需要能脱离真实数据独立分发。
"""
import json

# GUI 展示列：(内部key, 中文列名, 宽度)
GUI_COLUMNS = (
    ('seq', '序号', 50),
    ('full', '公司名称', 320),
    ('short', '公司简称', 200),
    ('code', '代号', 90),
    ('note', '备注', 160),
)


def load_rows(path):
    """加载行结构，返回 [{seq,full,short,code,note}, ...]。兼容旧扁平格式。"""
    with open(path, encoding='utf-8') as f:
        data = json.load(f)
    if 'rows' in data:
        return [dict(r) for r in data['rows']]
    # 兼容旧扁平格式 {rules:[{alias,code}]}
    return [{'seq': '', 'full': r.get('alias', ''), 'short': '',
             'code': r.get('code', ''), 'note': ''}
            for r in data.get('rules', [])]


def load_pan_alias_code(path):
    """读取配置里的「泛称 → 代表代号」表。

    有些简称是集团泛称，横跨多行、对应多个代号，光看别名无法唯一确定归属，
    需要人工指定代表代号。配置里没有该字段时返回空表，
    此时 rows_to_engine_rules 退回「取首次出现的代号」。
    """
    try:
        with open(path, encoding='utf-8') as f:
            data = json.load(f)
    except Exception:
        return {}
    pan = data.get('pan_alias_code')
    return dict(pan) if isinstance(pan, dict) else {}


def _aliases_of(row):
    """从一行提取所有别名：公司名称整体 + 公司简称按 '/' 拆分。"""
    res = []
    full = (row.get('full') or '').strip()
    if full:
        res.append(full)
    short = (row.get('short') or '').strip()
    for s in short.split('/'):
        s = s.strip()
        if s:
            res.append(s)
    return res


def rows_to_engine_rules(rows, pan_alias_code=None):
    """把行结构展开为引擎用的 [{alias, code}]，并对泛称消歧。

    pan_alias_code: {泛称: 代表代号}。同一别名多行出现且代号不同时：
      - 若在 pan_alias_code 中，取其代表代号；
      - 否则取首次出现的代号。
    代号为空的行不产生规则。
    """
    pan = pan_alias_code or {}
    alias_codes = {}      # alias -> [code, ...]（按行顺序）
    order = []
    for r in rows:
        code = (r.get('code') or '').strip()
        if not code:
            continue
        for a in _aliases_of(r):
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


def load_rules(path):
    """引擎用：加载并展开为 [{alias, code}]。"""
    return rows_to_engine_rules(load_rows(path), load_pan_alias_code(path))
