#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""从《脱敏工具映射表和需求文档.docx》解析预设映射对照表。

输出两份：
  - config/rules.json：行结构（序号/公司名称/公司简称/代号/备注），GUI 展示与编辑用；
    同时含展开后的扁平 rules（engine 用）与歧义统计。
  - docs/conflicts.md：4 个共用前缀泛称的消歧报告。

别名来源：每行的【公司名称】整体 + 【公司简称】按 "/" 拆分，均映射到该行代号。
消歧：同一别名多行出现且代号不同时，用 PAN_ALIAS_CODE 的显式泛称归属。
"""
import json
import os
import sys
import zipfile
from collections import OrderedDict, defaultdict
from datetime import datetime
from xml.etree import ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SRC = os.path.join(ROOT, "脱敏工具映射表和需求文档.docx")
OUT_JSON = os.path.join(ROOT, "config", "rules.json")
OUT_MD = os.path.join(ROOT, "docs", "conflicts.md")

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"


def read_first_table(path):
    z = zipfile.ZipFile(path)
    xml = z.read("word/document.xml").decode("utf-8")
    root = ET.fromstring(xml)
    body = root.find(f"{W}body")
    tbl = body.find(f"{W}tbl")
    rows = []
    for tr in tbl.findall(f"{W}tr"):
        cells = []
        for tc in tr.findall(f"{W}tc"):
            parts = []
            for p in tc.findall(f"{W}p"):
                parts.append("".join(t.text or "" for t in p.iter(f"{W}t")))
            cells.append("\n".join(s for s in parts if s).strip())
        rows.append(cells)
    return rows


def parse_rows(table):
    """解析表格为行记录，保留原始 5 列。"""
    header = table[0]
    idx = {name.strip(): i for i, name in enumerate(header)}
    ci = {k: idx.get(k) for k in ('序号', '公司名称', '公司简称', '代号', '备注')}

    def cell(row, key):
        i = ci[key]
        return row[i].strip() if i is not None and i < len(row) else ''

    records = []
    for row_no, row in enumerate(table[1:], start=1):
        full = cell(row, '公司名称')
        short = cell(row, '公司简称')
        code = cell(row, '代号')
        note = cell(row, '备注')
        seq = cell(row, '序号') or str(row_no)
        if not full and not short and not code:
            continue
        shorts = [s.strip() for s in short.split('/') if s.strip()]
        records.append({
            'seq': seq, 'full': full, 'short': short, 'code': code, 'note': note,
            'row': row_no, 'shorts': shorts,
            'aliases': ([full] if full else []) + shorts,
        })
    return records


def build_alias_map(records):
    am = defaultdict(list)
    for rec in records:
        for a in rec['aliases']:
            am[a].append((rec['row'], rec['code'], rec['full']))
    return am


def load_existing_pan(path):
    """继承上次生成配置里的泛称归属表。

    归属是人工判断的结果，重跑脚本不该丢掉。配置文件不存在（首次运行）
    时返回空表，此时歧义别名退回「取首行」并在冲突报告里列出来。
    """
    try:
        with open(path, encoding='utf-8') as f:
            pan = json.load(f).get('pan_alias_code')
        return dict(pan) if isinstance(pan, dict) else {}
    except Exception:
        return {}


def resolve(alias, occurrences, pan):
    codes = OrderedDict((code, None) for _, code, _ in occurrences)
    if len(codes) == 1:
        return occurrences[0][1], False, "唯一对应"
    if alias in pan:
        code = pan[alias]
        return code, True, f"泛称代表代号「{code}」(见配置 pan_alias_code，可调整)"
    first = min(occurrences, key=lambda x: x[0])
    return first[1], True, f"冲突默认取首行(第{first[0]}行)，需确认"


def main():
    table = read_first_table(SRC)
    records = parse_rows(table)
    alias_map = build_alias_map(records)
    pan = load_existing_pan(OUT_JSON)

    # 扁平规则（engine 用）+ 歧义统计
    rules = []
    ambiguous = []
    for alias, occ in alias_map.items():
        code, is_amb, reason = resolve(alias, occ, pan)
        rules.append({'alias': alias, 'code': code,
                      'ambiguous': is_amb, 'length': len(alias)})
        if is_amb:
            candidates = [f"第{row}行 代号「{c}」(全称: {full})"
                          for row, c, full in occ]
            ambiguous.append({'alias': alias, 'chosen': code,
                              'reason': reason, 'candidates': candidates})
    rules.sort(key=lambda r: (-r['length'], r['alias']))

    # 行结构（GUI 展示/编辑用），保留原始 5 列
    rows = [{'seq': r['seq'], 'full': r['full'], 'short': r['short'],
             'code': r['code'], 'note': r['note']} for r in records]

    os.makedirs(os.path.dirname(OUT_JSON), exist_ok=True)
    payload = {
        'version': 3,
        'pan_alias_code': pan,
        'source': os.path.basename(SRC),
        'columns': ['序号', '公司名称', '公司简称', '代号', '备注'],
        'match_mode': 'substring_case_insensitive',
        'ordering': 'alias_length_desc',
        'generated_at': datetime.now().strftime('%Y-%m-%d %H:%M:%S'),
        'row_count': len(rows),
        'ambiguous_count': len(ambiguous),
        'rows': rows,
        'rules': rules,  # 展开后的扁平别名，engine 用
    }
    with open(OUT_JSON, 'w', encoding='utf-8') as f:
        json.dump(payload, f, ensure_ascii=False, indent=2)

    # 冲突报告
    os.makedirs(os.path.dirname(OUT_MD), exist_ok=True)
    lines = ["# 映射冲突报告", "",
             f"生成时间: {payload['generated_at']}", "",
             f"行数: {len(rows)}　别名数: {len(rules)}　歧义别名: {len(ambiguous)}", ""]
    if not ambiguous:
        lines.append("无冲突别名。")
    else:
        lines.append("以下别名在原表多行出现且对应不同代号，已按配置 `pan_alias_code` 消歧；"
                     "不在其中的取首行。确认后把归属写入 `config/rules.json` 的 "
                     "`pan_alias_code` 字段，重跑本脚本会继承。")
        lines.append("")
        for i, a in enumerate(ambiguous, 1):
            lines.append(f"## {i}. 别名「{a['alias']}」")
            lines.append(f"- 默认代号: **{a['chosen']}**")
            lines.append(f"- 原因: {a['reason']}")
            lines.append("- 候选来源:")
            for c in a['candidates']:
                lines.append(f"  - {c}")
            lines.append("")
    with open(OUT_MD, 'w', encoding='utf-8') as f:
        f.write("\n".join(lines))

    print(f"[OK] 规则文件: {OUT_JSON}")
    print(f"[OK] 冲突报告: {OUT_MD}")
    print(f"行数: {len(rows)}　别名数: {len(rules)}　歧义别名: {len(ambiguous)}")
    if ambiguous:
        print("\n歧义别名清单:")
        for a in ambiguous:
            print(f"  - {a['alias']:20s} -> {a['chosen']}  (候选 {len(a['candidates'])} 个)")


if __name__ == "__main__":
    main()
