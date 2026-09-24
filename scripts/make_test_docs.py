#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成长文本测试文档集（test_docs/）。

公司名全部从 config/rules.json 读取，脚本本身不含任何真实名称 ——
映射表是敏感数据、不入代码库，而测试文档又必须用真实别名才能验证替换效果。
映射表缺失时会提示先准备配置（格式见 config/rules.example.json）。

用法：python scripts/make_test_docs.py
"""
import json
import os
import sys

import openpyxl
import pymupdf
from docx import Document

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.path.join(ROOT, 'test_docs')
RULES = os.path.join(ROOT, 'config', 'rules.json')


def load_rules():
    """读取映射表；返回 (全称列表, 简称列表, 泛称列表, 行记录)。"""
    if not os.path.exists(RULES):
        sys.exit(f'未找到映射表: {RULES}\n'
                 f'请先准备配置（格式见 config/rules.example.json）。')
    with open(RULES, encoding='utf-8') as f:
        data = json.load(f)
    rows = [r for r in data.get('rows', []) if (r.get('code') or '').strip()]
    fulls, shorts = [], []
    for r in rows:
        if (r.get('full') or '').strip():
            fulls.append(r['full'].strip())
        for s in (r.get('short') or '').split('/'):
            if s.strip():
                shorts.append(s.strip())
    pans = [k for k in (data.get('pan_alias_code') or {}) if k]
    return fulls, list(dict.fromkeys(shorts)), pans, rows


def build_lines(fulls, shorts, pans):
    """拼测试文本行，覆盖全称 / 简称 / 泛称三类别名。"""
    lines = ['年度内审测试文档']
    for i, full in enumerate(fulls, 1):
        lines.append(f'{i}、{full}为本期审计对象。')
    for i in range(0, len(shorts), 4):
        lines.append('关联方核对：' + '、'.join(shorts[i:i + 4]) + '。')
    if pans:
        lines.append('泛称检查：' + '、'.join(pans) + '。')
    return lines


def make_docx(fulls, rows):
    doc = Document()
    doc.add_heading('年度内审测试文档', level=1)
    for i, full in enumerate(fulls, 1):
        doc.add_paragraph(f'{i}、{full}为本期审计对象，需核对关联交易。')
    t = doc.add_table(rows=min(len(rows), 12) + 1, cols=2)
    t.style = 'Light Grid Accent 1'
    t.cell(0, 0).text = '主体全称'
    t.cell(0, 1).text = '预期代号'
    for i, r in enumerate(rows[:12], start=1):
        t.cell(i, 0).text = (r.get('full') or '').strip()
        t.cell(i, 1).text = (r.get('code') or '').strip()
    doc.save(os.path.join(OUT, '内审测试文档.docx'))


def make_xlsx(fulls, shorts):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = '关联交易清单'
    ws.append(['序号', '交易主体', '对手方', '金额(万元)', '备注'])
    for i, full in enumerate(fulls, 1):
        other = shorts[i % len(shorts)] if shorts else ''
        ws.append([i, full, other, 100 * i, '测试数据'])
    ws.append(['合计', '', '', f'=SUM(D2:D{len(fulls) + 1})', '公式不应被改'])
    for col, w in (('A', 8), ('B', 46), ('C', 24), ('D', 14), ('E', 14)):
        ws.column_dimensions[col].width = w
    wb.save(os.path.join(OUT, '关联交易清单.xlsx'))


def make_txt(lines):
    with open(os.path.join(OUT, '审计说明.txt'), 'w', encoding='utf-8') as f:
        f.write('\n\n'.join(lines) + '\n')


def make_pdf(lines):
    doc = pymupdf.open()
    page = doc.new_page(width=780, height=900)
    font = pymupdf.Font('china-s')
    y = 50
    for ln in lines:
        if y > 850:                       # 超出页高另起一页
            page = doc.new_page(width=780, height=900)
            y = 50
        # 用 TextWriter 而非 insert_text：后者在系统有同名字体时按系统字体
        # 绘制并按页宽静默丢字符，文本层截断后残留检查就失真了
        tw = pymupdf.TextWriter(page.rect)
        tw.append((40, y), ln, font=font, fontsize=10)
        tw.write_text(page)
        y += 18
    doc.save(os.path.join(OUT, '调研报告.pdf'))


def main():
    fulls, shorts, pans, rows = load_rules()
    os.makedirs(OUT, exist_ok=True)
    lines = build_lines(fulls, shorts, pans)
    make_docx(fulls, rows)
    make_xlsx(fulls, shorts)
    make_txt(lines)
    make_pdf(lines)
    print(f'已生成 {len(fulls)} 个全称 / {len(shorts)} 个简称 / {len(pans)} 个泛称的测试文档')
    print(f'输出目录: {OUT}')


if __name__ == '__main__':
    main()