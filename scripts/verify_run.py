#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""端到端验证：对 samples/ 批量脱敏到 out_samples/，并检查输出是否残留公司名称。"""
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'src'))

from desensitize.batch import process_batch
from desensitize.engine import Engine
from desensitize.logger import Logger
from desensitize.mapping import load_rules

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RULES = os.path.join(ROOT, 'config', 'rules.json')
SAMPLES = os.path.join(ROOT, 'samples')
OUT = os.path.join(ROOT, 'out_samples')


def read_text(path):
    ext = os.path.splitext(path)[1].lower()
    if ext == '.txt':
        for enc in ('utf-8', 'gbk'):
            try:
                return open(path, encoding=enc).read()
            except UnicodeDecodeError:
                continue
    elif ext == '.docx':
        from docx import Document
        d = Document(path)
        body = '\n'.join(p.text for p in d.paragraphs)
        for t in d.tables:
            for r in t.rows:
                for c in r.cells:
                    body += '\n' + c.text
        return body
    elif ext == '.xlsx':
        import openpyxl
        wb = openpyxl.load_workbook(path)
        parts = []
        for ws in wb.worksheets:
            for row in ws.iter_rows():
                for c in row:
                    if isinstance(c.value, str):
                        parts.append(c.value)
        return '\n'.join(parts)
    elif ext == '.pdf':
        import pymupdf
        doc = pymupdf.open(path)
        return ''.join(page.get_text() for page in doc)
    return ''


def main():
    eng = Engine(load_rules(RULES))
    log = Logger()
    process_batch(SAMPLES, OUT, eng, log)
    print('=== 汇总 ===')
    print(log.summary())
    print('=== 明细 ===')
    for r in log.records:
        print(f"{r['status']:8s} hits={r['hits']:3d} "
              f"{os.path.basename(r['path'])} {r['reason']}")
    print('=== 残留检查（输出应无公司名称，hits=0）===')
    leaks = 0
    for fn in sorted(os.listdir(OUT)):
        text = read_text(os.path.join(OUT, fn))
        h = eng.hit_count(text)
        print(f'  {fn:14s} 残留命中={h}')
        leaks += h
    print(f'\n残留命中合计: {leaks}  {"✅ 脱敏完整" if leaks == 0 else "❌ 有残留"}')


if __name__ == '__main__':
    main()
