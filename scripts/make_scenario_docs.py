#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成一份贴近真实业务的综合测试文档，覆盖全部四类待脱敏内容。

从 config/rules.json 取真实数据（本地测试用，不入库）：
公司名 / 银行账号 / 地址 / 法定代表人 / 电话。
长地址故意用 insert_textbox 排版，让它自动断行 —— 用来验证跨行替换。
"""
import json
import os
import sys

import pymupdf
from docx import Document

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.path.join(ROOT, 'test_docs')
RULES = os.path.join(ROOT, 'config', 'rules.json')

_FONT = None


def _font():
    """惰性构造内置 CJK 字体对象；绘制与度量共用它，宽度才一致。"""
    global _FONT
    if _FONT is None:
        _FONT = pymupdf.Font('china-s')
    return _FONT


def load():
    """按 v5 的三表结构取数据（公司 / 银行账户 / 其他信息）。"""
    with open(RULES, encoding='utf-8') as f:
        d = json.load(f)
    companies = [c for c in d.get('rows', []) if (c.get('code') or '').strip()]
    banks = [b for b in d.get('banks', []) if (b.get('account') or '').strip()][:4]
    others = d.get('others', [])

    def kind(k, n):
        return [o for o in others if o.get('kind') == k][:n]

    return companies, banks, kind('地址', 3), kind('法定代表人', 3), kind('电话', 3)


def acct(b):
    """账号文本。"""
    return b.get('account', '')


def txt(o):
    """其他信息表里的内容文本。"""
    return o.get('text', '')


def bank_name(b):
    return b.get('bank', '')


def make_pdf(companies, banks, addrs, people, phones):
    doc = pymupdf.open()
    # 用更宽的页面 + 小字号：PyMuPDF 的 insert_text 超出页宽会**丢字符**，
    # 文本层一旦被截断，脱敏时自然匹配不到，测试结果就没意义了。
    page = doc.new_page(width=780, height=900)
    y = 50
    RIGHT = 760

    def put(text, size=10, indent=0):
        nonlocal y, page
        if y > 850:
            page = doc.new_page(width=780, height=900)
            y = 50
        for ln in text.split('\n'):
            # 用 TextWriter：insert_text 在系统有同名字体时会按系统字体绘制
            # 并按页宽静默丢字符，文本层被截断后残留检查就查不出来了
            tw = pymupdf.TextWriter(page.rect)
            tw.append((40 + indent, y), ln, font=_font(), fontsize=size)
            tw.write_text(page)
            y += size + 8

    put('付款与关联方核对通知', 14)
    y += 6
    c = companies[0]
    put(f'一、收款主体：{c["full"]}（简称 {c["short"].split("/")[0]}，代号 {c["code"]}）')
    put(f'    开户行：{bank_name(banks[0])}')
    put(f'    银行账号：{acct(banks[0])}')
    put(f'    法定代表人：{txt(people[0])}    联系电话：{txt(phones[0])}')
    # 长地址用 textbox 排版，会自动断行 —— 用来验证跨行替换
    put('    注册地址：')
    rect = pymupdf.Rect(60, y, RIGHT, y + 70)
    page.insert_textbox(rect, txt(addrs[0]), fontname='china-s', fontsize=10)
    y += 70

    put('二、关联方及收款账户：')
    for i, b in enumerate(banks[1:], 1):
        who = companies[i]['full'] if i < len(companies) else '关联方'
        person = txt(people[i]) if i < len(people) else ''
        phone = txt(phones[i]) if i < len(phones) else ''
        put(f'    {i}. {who}  账号 {acct(b)}  联系人 {person}  {phone}', indent=6)
    put('三、其他地址：')
    for a in addrs[1:]:
        rect = pymupdf.Rect(60, y, RIGHT, y + 50)
        page.insert_textbox(rect, txt(a), fontname='china-s', fontsize=10)
        y += 50
    doc.save(os.path.join(OUT, '综合测试_付款通知.pdf'))


def make_docx(companies, addrs, people, phones):
    doc = Document()
    doc.add_heading('关联方信息核对表', level=1)
    for c in companies[:6]:
        doc.add_paragraph(f'{c["full"]}（{c["short"].split("/")[0]}）代号 {c["code"]}，'
                          f'地址 {txt(addrs[0])}，法定代表人 {txt(people[0])}，'
                          f'电话 {txt(phones[0])}。')
    t = doc.add_table(rows=min(len(companies), 8) + 1, cols=3)
    t.style = 'Light Grid Accent 1'
    for i, h in enumerate(('主体', '注册地址', '法定代表人/电话')):
        t.cell(0, i).text = h
    for i, c in enumerate(companies[:8], start=1):
        t.cell(i, 0).text = c['full']
        t.cell(i, 1).text = txt(addrs[i % len(addrs)])
        t.cell(i, 2).text = f'{txt(people[i % len(people)])} / {txt(phones[i % len(phones)])}'
    doc.save(os.path.join(OUT, '综合测试_核对表.docx'))


if __name__ == '__main__':
    os.makedirs(OUT, exist_ok=True)
    data = load()
    make_pdf(*data)
    make_docx(data[0], data[2], data[3], data[4])
    print('已生成：')
    print(' ', os.path.join(OUT, '综合测试_付款通知.pdf'))
    print(' ', os.path.join(OUT, '综合测试_核对表.docx'))