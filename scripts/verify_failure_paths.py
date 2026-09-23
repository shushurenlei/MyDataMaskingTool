#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""失败路径验证：损坏文件 / 不支持格式 / 只读输出目录 / 输入不存在 /
扫描件跳过 / GUI 整批异常仍落盘日志。"""
import os
import shutil
import stat
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '..', 'src'))

import pymupdf                                          # noqa: E402
from docx import Document                               # noqa: E402
import desensitize.webapp as webapp                     # noqa: E402
from desensitize.batch import process_batch             # noqa: E402
from desensitize.engine import Engine                   # noqa: E402
from desensitize.logger import Logger                   # noqa: E402
from desensitize.mapping import load_config, rows_to_engine_rules  # noqa: E402

SRC = '/tmp/fail_docs'
OUT = '/tmp/fail_out'
LOGS = '/tmp/fail_logs'
RULES = os.path.join(HERE, '..', 'config', 'rules.json')


def build_fixtures():
    shutil.rmtree(SRC, ignore_errors=True)
    shutil.rmtree(OUT, ignore_errors=True)
    shutil.rmtree(LOGS, ignore_errors=True)
    os.makedirs(os.path.join(SRC, 'sub'))
    Document().save(os.path.join(SRC, 'ok_正常.docx'))
    with open(os.path.join(SRC, 'ok_正常.txt'), 'w', encoding='utf-8') as f:
        f.write('内审测试文本，内容无关紧要，只要求文件可正常读取')
    with open(os.path.join(SRC, 'sub', 'ok_子目录.txt'), 'w', encoding='utf-8') as f:
        f.write('子目录内的测试文本')
    for name in ('坏_docx.docx', '坏_xlsx.xlsx', '坏_pdf.pdf', '未知格式.xyz'):
        with open(os.path.join(SRC, name), 'w', encoding='utf-8') as f:
            f.write('这不是一个合法的文件内容')
    # 扫描件：有图形、无任何文本 -> 应记 skipped 而非 failed
    doc = pymupdf.open()
    page = doc.new_page()
    page.draw_rect(pymupdf.Rect(100, 100, 300, 200), fill=(0.9, 0.9, 0.9))
    doc.save(os.path.join(SRC, '扫描件.pdf'))


def engine():
    tables, pan = load_config(os.path.join(HERE, '..', 'config', 'rules.json'))
    return Engine(rows_to_engine_rules(tables['rows'], pan,
                                       tables['banks'], tables['others']))


def show(title, logger):
    print(f'--- {title} ---')
    for r in logger.records:
        print(f"  {r['status']:8s} {os.path.basename(r['path']):18s} "
              f"hits={r['hits']:<3} {r['reason']}")
    print(f'  汇总: {logger.summary()}\n')


def main():
    build_fixtures()

    # 场景 1：混合正常/损坏/不支持格式，应逐个记状态且不中断
    lg1 = Logger()
    process_batch(SRC, OUT, engine(), lg1)
    show('场景1 混合目录', lg1)

    # 场景 2：输出目录不可写 -> 每个文件记 failed，整批不崩
    ro = '/tmp/fail_ro'
    shutil.rmtree(ro, ignore_errors=True)
    os.makedirs(ro)
    os.chmod(ro, stat.S_IRUSR | stat.S_IXUSR)
    lg2 = Logger()
    try:
        process_batch(SRC, ro, engine(), lg2)
        show('场景2 只读输出目录', lg2)
    except Exception as e:
        print(f'--- 场景2 只读输出目录 ---\n  整批异常（不应发生）: {e}\n')
    finally:
        os.chmod(ro, stat.S_IRWXU)

    # 场景 3：输入路径不存在 -> 明确报错，而非静默完成
    lg3 = Logger()
    try:
        process_batch('/tmp/不存在的目录', OUT, engine(), lg3)
        print(f'--- 场景3 输入不存在 ---\n  静默完成（不应发生）: {lg3.summary()}\n')
    except Exception as e:
        print(f'--- 场景3 输入不存在 ---\n  {type(e).__name__}: {e}\n')

    # 场景 4：GUI 整批异常 -> 走 onFail，且已处理记录仍落盘
    webapp._logs_dir = lambda: LOGS      # 日志改到 /tmp，避免污染项目根
    calls = []

    class FakeWindow:
        def evaluate_js(self, js):
            calls.append(js)

    api = webapp.Api()
    api.set_window(FakeWindow())
    api.tables, api.pan_alias_code = load_config(RULES)
    api.start_desensitize('/tmp/不存在的目录', OUT)
    time.sleep(1.5)
    print('--- 场景4 GUI 整批失败 ---')
    for c in calls:
        print('  前端收到:', c[:160])
    saved = os.listdir(LOGS) if os.path.isdir(LOGS) else []
    print(f'  日志落盘: {saved or "无"}\n')

    # 场景 5：GUI 单文件失败混在一批里 -> 走 onDone，failed 计入汇总并落盘
    calls.clear()
    api.tables, api.pan_alias_code = load_config(RULES)
    api.start_desensitize(SRC, OUT)
    time.sleep(2.5)
    print('--- 场景5 GUI 混合批次 ---')
    for c in calls:
        if c.startswith('window.onDone') or c.startswith('window.onFail'):
            print('  前端收到:', c[:200])
    saved = sorted(os.listdir(LOGS)) if os.path.isdir(LOGS) else []
    print(f'  日志落盘: {saved or "无"}')
    for f in saved:
        print(f'  --- {f} ---')
        with open(os.path.join(LOGS, f), encoding='utf-8-sig') as fh:
            print('  ' + fh.read().replace('\n', '\n  '))

    # 场景 6：整批跑到一半抛异常 -> 已处理记录仍须落盘（否则前面白干）
    real_batch = webapp.process_batch

    def boom(src, out, eng, lg, progress_cb=None):
        lg.log('/内审/已处理A.docx', 'ok', 5)
        lg.log('/内审/已处理B.pdf', 'ok', 2)
        raise RuntimeError('模拟处理中崩溃')

    webapp.process_batch = boom
    calls.clear()
    api.start_desensitize(SRC, OUT)
    time.sleep(1.0)
    print('--- 场景6 中途崩溃 ---')
    for c in calls:
        print('  前端收到:', c[:200])
    saved = sorted(os.listdir(LOGS)) if os.path.isdir(LOGS) else []
    print(f'  日志文件: {saved}')
    for f in saved:
        with open(os.path.join(LOGS, f), encoding='utf-8-sig') as fh:
            print('  ' + fh.read().strip().replace('\n', '\n  '))
    webapp.process_batch = real_batch


if __name__ == '__main__':
    main()