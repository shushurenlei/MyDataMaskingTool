#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""解析「脱敏工具映射表v2.docx」，生成 config/rules.json。

v2 比 v1 多了两类要脱敏的内容，都按「塞进现有 5 列表格」的方式并入，
因此引擎与界面都不用改：

  表0 公司映射   序号|公司名称|公司简称|代号|备注   -> 原样保留
  表1 银行账户   账号|开户行|代号                  -> 账号 -> ****，开户行记入备注
  表2 其他信息   地址|法定代表人/电话              -> 地址/姓名/电话 各占一行 -> ****

放法要点：内容一律填「公司名称」列（full），「公司简称」列留空 ——
简称列会按 "/" 拆分，而地址本身就可能含 "/"（如"...40楼 / /中国深圳..."），
填进去会被拆坏。

用法：python scripts/parse_mapping_v2.py
"""
import json
import os
import sys
import zipfile
from datetime import datetime
from xml.etree import ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SRC = os.path.join(ROOT, '脱敏工具映射表v2.docx')
OUT = os.path.join(ROOT, 'config', 'rules.json')

W = '{http://schemas.openxmlformats.org/wordprocessingml/2006/main}'
MASK = '****'


def read_tables(path):
    """按文档顺序读出所有表格，每个表格是 list[list[str]]。"""
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read('word/document.xml').decode('utf-8'))
    tables = []
    for tbl in root.iter(f'{W}tbl'):
        rows = []
        for tr in tbl.findall(f'{W}tr'):
            cells = []
            for tc in tr.findall(f'{W}tc'):
                parts = [''.join(t.text or '' for t in p.iter(f'{W}t'))
                         for p in tc.findall(f'{W}p')]
                # 单元格可能含多个段落（如被换行断开的地址），要拼成连续文本：
                # 留换行符的话别名与文档里的实际文本对不上，永远匹配不到。
                cells.append(''.join(s for s in parts if s).strip())
            rows.append(cells)
        tables.append(rows)
    return tables


def cell(row, i):
    return row[i].strip() if i < len(row) else ''


def data_rows(table):
    """跳过表头行。

    不能对所有表统一 rows[1:]：本文件的表1（银行账户）**没有表头**，
    第一行就是账号，统一跳过会漏掉第一个账号。
    判据：表头第一列是字段名（文字），账号则是纯数字。
    """
    if table and not cell(table[0], 0).replace('-', '').isdigit():
        return table[1:]
    return table


def parse_companies(rows):
    """表0：保留 5 列原样。"""
    out = []
    for row in data_rows(rows):
        full, short, code = cell(row, 1), cell(row, 2), cell(row, 3)
        if not (full or short or code):
            continue
        out.append({'seq': cell(row, 0), 'full': full, 'short': short,
                    'code': code, 'note': cell(row, 4)})
    return out


def parse_banks(rows):
    """表1：银行账户 -> {seq, account, bank, code, note}。

    开户行只作对照信息存在 bank 字段，不参与替换。
    """
    out = []
    for i, row in enumerate(data_rows(rows), 1):
        account, bank = cell(row, 0), cell(row, 1)
        if not account:
            continue
        out.append({'seq': str(i), 'account': account, 'bank': bank,
                    'code': MASK, 'note': ''})
    return out


def parse_others(rows):
    """表2：地址 / 法定代表人 / 电话 -> {seq, text, kind, code, note}。

    只对第二列按 "/" 拆分（地址列本身可能含 "/"，不能拆）。
    """
    out, seen = [], set()

    def add(text, kind):
        text = (text or '').strip()
        if not text or text in seen:
            return
        seen.add(text)
        out.append({'seq': str(len(out) + 1), 'text': text, 'kind': kind,
                    'code': MASK, 'note': ''})

    for row in data_rows(rows):
        add(cell(row, 0), '地址')
        person_cell = cell(row, 1)
        if not person_cell:
            continue
        for p in (x.strip() for x in person_cell.split('/')):
            if not p:
                continue
            # 电话判据：去掉常见分隔符后是纯数字
            digits = p.replace('-', '').replace(' ', '')
            add(p, '电话' if digits.isdigit() else '法定代表人')
    return out


def main():
    if not os.path.exists(SRC):
        sys.exit(f'未找到 {SRC}')
    tables = read_tables(SRC)
    if len(tables) < 3:
        sys.exit(f'文档结构与预期不符：读到 {len(tables)} 张表，期望至少 3 张')

    companies = parse_companies(tables[0])
    banks = parse_banks(tables[1])
    others = parse_others(tables[2])

    # 保留原有的泛称归属表（一个简称横跨多行、代号不同时的代表代号）
    pan = {}
    if os.path.exists(OUT):
        try:
            with open(OUT, encoding='utf-8') as f:
                pan = json.load(f).get('pan_alias_code') or {}
        except Exception:
            pan = {}

    sys.path.insert(0, os.path.join(ROOT, 'src'))
    from desensitize.mapping import rows_to_engine_rules   # noqa: E402

    payload = {
        'version': 5,
        'pan_alias_code': pan,
        'source': os.path.basename(SRC),
        'columns': {
            'rows': ['序号', '公司名称', '公司简称', '代号', '备注'],
            'banks': ['序号', '银行账号', '开户行', '代号', '备注'],
            'others': ['序号', '内容', '类型', '代号', '备注'],
        },
        'match_mode': 'substring_case_insensitive',
        'ordering': 'alias_length_desc',
        'generated_at': datetime.now().strftime('%Y-%m-%d %H:%M:%S'),
        # 三类内容各用一张表，混在一张里根本看不出哪行是什么
        'rows': companies,
        'banks': banks,
        'others': others,
        'rules': rows_to_engine_rules(companies, pan, banks, others),
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, 'w', encoding='utf-8') as f:
        json.dump(payload, f, ensure_ascii=False, indent=2)

    print(f'公司映射 {len(companies)} 条')
    print(f'银行账户 {len(banks)} 条  -> {MASK}')
    print(f'其他信息 {len(others)} 条  -> {MASK}')
    print(f'合计 {len(companies) + len(banks) + len(others)} 行，'
          f'展开别名 {len(payload["rules"])} 个')
    print(f'已写入 {OUT}')


if __name__ == '__main__':
    main()