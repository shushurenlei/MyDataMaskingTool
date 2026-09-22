#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成测试文档集 → 批量脱敏 → 打印脱敏后内容，直观看代号替换效果。"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '..', 'src'))
sys.path.insert(0, HERE)

from desensitize.batch import process_batch
from desensitize.engine import Engine
from desensitize.logger import Logger
from desensitize.mapping import load_rules

import make_test_docs
import verify_run

ROOT = os.path.join(HERE, '..')
TEST = os.path.join(ROOT, 'test_docs')
OUT = os.path.join(ROOT, 'test_out')
RULES = os.path.join(ROOT, 'config', 'rules.json')

# 1. 生成测试文档
make_test_docs.make_docx()
make_test_docs.make_xlsx()
make_test_docs.make_txt()
make_test_docs.make_pdf()
print(f'测试文档已生成于: {TEST}\n')

# 2. 批量脱敏
eng = Engine(load_rules(RULES))
log = Logger()
process_batch(TEST, OUT, eng, log)
print('=== 汇总 ===')
print(log.summary())
print('\n=== 明细 ===')
for r in log.records:
    print(f"{r['status']:8s} hits={r['hits']:3d} {r['path'].split('/')[-1]} {r['reason']}")

# 3. 展示脱敏后内容
print('\n=== 脱敏后内容预览 ===')
for fn in sorted(os.listdir(OUT)):
    text = verify_run.read_text(os.path.join(OUT, fn))
    print(f'\n----- {fn} -----')
    print(text.strip()[:600])
