#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成一套贴近真实业务的测试文档（test_docs/测试素材/）。

覆盖四种格式 × 四类待脱敏内容，并特意照顾几个容易出问题的场景：
  · PDF 长地址被换行切断（跨行匹配）
  · docx 表格 + 页眉页脚
  · xlsx 公式不被误改
  · 英文别名大小写变体
  · 简称与全称混用、同一主体反复出现
  · 混入一个不支持格式的文件，验证会被正确跳过

数据全部从 config/rules.json 读取，脚本本身不含真实数据。
用法：python scripts/make_test_pack.py
"""
import json
import os
import sys

import openpyxl
import pymupdf
from docx import Document
from docx.shared import Pt

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
RULES = os.path.join(ROOT, 'config', 'rules.json')
OUT = os.path.join(ROOT, 'test_docs', '测试素材')


def load():
    """把三类映射表读成便于造文档的形状。"""
    with open(RULES, encoding='utf-8') as f:
        d = json.load(f)
    companies = [c for c in d.get('rows', []) if (c.get('code') or '').strip()]
    banks = [b for b in d.get('banks', []) if (b.get('account') or '').strip()]
    others = [o for o in d.get('others', []) if (o.get('text') or '').strip()]
    addrs = [o['text'] for o in others if o.get('kind') == '地址']
    people = [o['text'] for o in others if o.get('kind') == '法定代表人']
    phones = [o['text'] for o in others if o.get('kind') == '电话']
    # 英文别名（像 Zeta Pay (Hong Kong) Limited 那种）单列出来测大小写
    english = [c['full'] for c in companies if c['full'].isascii()]
    return companies, banks, addrs, people, phones, english


def full_of(c):
    return c['full']


_FONT = None


def _font():
    """惰性构造内置 CJK 字体对象；绘制与度量共用它，保证宽度一致。"""
    global _FONT
    if _FONT is None:
        _FONT = pymupdf.Font('china-s')
    return _FONT


def short_of(c):
    return (c.get('short') or '').split('/')[0].strip() or c['full']


def make_docx_payment(companies, banks, people, phones):
    """付款申请书：表格 + 页眉页脚。"""
    doc = Document()
    sec = doc.sections[0]
    sec.header.paragraphs[0].text = f'付款申请书 · 付款方：{full_of(companies[0])}'
    sec.footer.paragraphs[0].text = f'联系人：{people[0]}  电话：{phones[0]}'

    doc.add_heading('付款申请书', level=1)
    doc.add_paragraph(f'致：{full_of(companies[1] if len(companies) > 1 else companies[0])}')
    doc.add_paragraph('请按下列账户办理付款，付款方信息见页眉。')

    rows = min(len(banks), 8)
    t = doc.add_table(rows=rows + 1, cols=3)
    t.style = 'Light Grid Accent 1'
    for i, h in enumerate(('收款账户', '开户行', '法定代表人')):
        t.cell(0, i).text = h
    for i in range(rows):
        t.cell(i + 1, 0).text = banks[i]['account']
        t.cell(i + 1, 1).text = banks[i].get('bank', '')
        t.cell(i + 1, 2).text = people[i % len(people)] if people else ''
    doc.save(os.path.join(OUT, '01_付款申请书.docx'))


def make_xlsx_list(companies, banks, addrs):
    """关联方清单：多列 + 长地址 + 公式。"""
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = '关联方清单'
    ws.append(['序号', '主体名称', '简称', '银行账号', '注册地址', '备注'])
    for i, c in enumerate(companies[:15], 1):
        b = banks[i % len(banks)] if banks else {'account': ''}
        ws.append([i, full_of(c), short_of(c), b.get('account', ''),
                   addrs[i % len(addrs)] if addrs else '', ''])
    ws.append(['合计', '', '', f'=COUNTA(D2:D{len(companies[:15]) + 1})', '', '公式不应被改'])
    for col, w in (('A', 6), ('B', 44), ('C', 16), ('D', 26), ('E', 46), ('F', 18)):
        ws.column_dimensions[col].width = w
    wb.save(os.path.join(OUT, '02_关联方清单.xlsx'))


def make_xlsx_accounts(banks, companies):
    """银行账户明细：密集账号，验证逐条替换。"""
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = '银行账户'
    ws.append(['序号', '账号', '开户行', '所属主体'])
    for i, b in enumerate(banks, 1):
        c = companies[i % len(companies)] if companies else {'full': ''}
        ws.append([i, b['account'], b.get('bank', ''), full_of(c)])
    for col, w in (('A', 6), ('B', 26), ('C', 40), ('D', 44)):
        ws.column_dimensions[col].width = w
    wb.save(os.path.join(OUT, '03_银行账户明细.xlsx'))


def make_pdf_report(companies, banks, addrs, people, phones, english):
    """审计报告：多页 + 长地址跨行 + 同一主体反复出现。"""
    doc = pymupdf.open()
    W, H = 780, 900
    RIGHT = 740
    page = doc.new_page(width=W, height=H)
    y = 55

    def newpage():
        nonlocal page, y
        page = doc.new_page(width=W, height=H)
        y = 55

    def put(text, size=10, indent=0):
        """插一行。

        必须用 TextWriter 而不是 insert_text ——
        china-s 在系统里映射到 Heiti（ASCII 全角），而 Font('china-s') 的
        度量按内置字体（ASCII 半角）算，两者差 40%，于是 insert_text
        会按页宽**静默丢字符**，文本层被截断后残留检查就形同虚设。
        TextWriter 用同一个 Font 对象绘制，度量与渲染一致，字体会嵌入 PDF。
        """
        nonlocal y
        if y > 840:
            newpage()
        tw = pymupdf.TextWriter(page.rect)
        tw.append((40 + indent, y), text, font=_font(), fontsize=size)
        tw.write_text(page)
        y += size + 7

    def wrap(text, size=10, indent=30, lines=5):
        """用 textbox 排版，长文本自动断行 —— 专门用来测跨行匹配。

        返回值 < 0 表示没放下（会被静默丢弃），调用方据此提示，避免
        生成出一份"看起来有、其实文本层是空的"测试文档。
        """
        nonlocal y
        h = (size + 7) * lines + 8
        if y + h > 840:
            newpage()
        rc = page.insert_textbox(pymupdf.Rect(40 + indent, y, RIGHT, y + h),
                                 text, fontname='china-s', fontsize=size)
        if rc < 0:
            print(f'  [警告] textbox 放不下，内容可能丢失: {text[:24]}…')
        y += h

    put('年度关联方审计报告', 15)
    y += 8
    put('一、审计范围')
    for i, c in enumerate(companies[:8], 1):
        put(f'  {i}. {full_of(c)}（简称 {short_of(c)}）为本期审计对象。')
    put('')
    put('二、资金往来')
    for i, b in enumerate(banks[:5], 1):
        put(f'  {i}. 账户 {b["account"]}，开户行{b.get("bank", "")}，'
            f'联系人 {people[i % len(people)] if people else ""}'
            f'，电话 {phones[i % len(phones)] if phones else ""}。')
    put('')
    put('三、注册地址（长地址会自动换行，验证跨行是否漏替）')
    for i, a in enumerate(addrs[:4], 1):
        put(f'  {i}. ')
        wrap(a)
    put('')
    if english:
        put('四、英文别名大小写测试')
        put(f'  原文：{english[0]}')
        put(f'  小写：{english[0].lower()}')
        put(f'  大写：{english[0].upper()}')
    doc.save(os.path.join(OUT, '04_审计报告.pdf'))


def make_txt_directory(companies, people, phones, addrs, english):
    """通讯录：姓名/电话密集 + 英文别名大小写变体。"""
    lines = ['关联方通讯录', '=' * 40, '']
    for i, c in enumerate(companies[:12]):
        lines.append(f'{i + 1}. {full_of(c)}')
        lines.append(f'   简称：{short_of(c)}')
        if people:
            lines.append(f'   法定代表人：{people[i % len(people)]}')
        if phones:
            lines.append(f'   联系电话：{phones[i % len(phones)]}')
        if addrs:
            lines.append(f'   注册地址：{addrs[i % len(addrs)]}')
        lines.append('')
    if english:
        lines += ['英文别名大小写对照：', f'  {english[0]}', f'  {english[0].lower()}',
                  f'  {english[0].upper()}', '']
    lines += ['主体简称速查：', '  ' + ' / '.join(short_of(c) for c in companies[:12])]
    with open(os.path.join(OUT, '05_通讯录.txt'), 'w', encoding='utf-8') as f:
        f.write('\n'.join(lines) + '\n')


def make_unsupported():
    """混一个不支持格式，验证会被记 skipped 而不是 failed。"""
    with open(os.path.join(OUT, '06_不支持的格式.txt.png'), 'wb') as f:
        f.write(b'\x89PNG\r\n\x1a\n' + b'\x00' * 64)


def main():
    if not os.path.exists(RULES):
        sys.exit(f'未找到映射表: {RULES}')
    os.makedirs(OUT, exist_ok=True)
    for f in os.listdir(OUT):
        os.remove(os.path.join(OUT, f))

    companies, banks, addrs, people, phones, english = load()
    make_docx_payment(companies, banks, people, phones)
    make_xlsx_list(companies, banks, addrs)
    make_xlsx_accounts(banks, companies)
    make_pdf_report(companies, banks, addrs, people, phones, english)
    make_txt_directory(companies, people, phones, addrs, english)
    make_unsupported()

    print('已生成测试素材 ->', OUT)
    for f in sorted(os.listdir(OUT)):
        print('  ', f)


if __name__ == '__main__':
    main()