"""批量处理：遍历文件/文件夹，保留相对目录结构，分发给各格式处理器。"""
import os

from .logger import Logger
from .processors.base import ProcessError, SkipFile
from .processors.docx_proc import DocxProcessor
from .processors.pdf_proc import PdfProcessor
from .processors.txt_proc import TxtProcessor
from .processors.xlsx_proc import XlsxProcessor

PROCESSORS = [DocxProcessor(), XlsxProcessor(), PdfProcessor(), TxtProcessor()]
_EXT_MAP = {}
for _p in PROCESSORS:
    for _e in _p.extensions:
        _EXT_MAP[_e] = _p


def _safe_name(name):
    """避免替换出的代号含路径分隔符导致意外建子目录。"""
    return name.replace('/', '_').replace('\\', '_')


def _desensitize_rel_path(rel, engine):
    """对相对路径中的目录名与文件名（不含扩展名）做脱敏替换。"""
    rel_dir, filename = os.path.split(rel)
    if rel_dir and rel_dir != '.':
        parts = [_safe_name(engine.apply(p)) for p in rel_dir.split(os.sep)
                 if p and p != '.']
        new_dir = os.path.join(*parts) if parts else ''
    else:
        new_dir = ''
    stem, ext = os.path.splitext(filename)
    new_name = _safe_name(engine.apply(stem)) + ext
    return os.path.join(new_dir, new_name) if new_dir else new_name


def _unique_dst(dst, used_dsts):
    """若多个源文件脱敏后撞名，自动追加 _1/_2 避免互相覆盖。"""
    key = os.path.normcase(os.path.abspath(dst))
    if key not in used_dsts:
        used_dsts.add(key)
        return dst
    parent, filename = os.path.split(dst)
    stem, ext = os.path.splitext(filename)
    seq = 1
    while True:
        cand = os.path.join(parent, f'{stem}_{seq}{ext}')
        ckey = os.path.normcase(os.path.abspath(cand))
        if ckey not in used_dsts:
            used_dsts.add(ckey)
            return cand
        seq += 1


def process_one(src, dst, engine, logger):
    if os.path.basename(src).startswith('~$'):
        logger.log(src, 'skipped', reason='Office 临时锁文件')
        return
    ext = os.path.splitext(src)[1].lower()
    proc = _EXT_MAP.get(ext)
    if not proc:
        logger.log(src, 'skipped', reason='不支持的格式')
        return
    try:
        # 建输出目录放在 try 内：目录不可写时只让当前文件记 failed，
        # 不至于把整批中断掉。
        os.makedirs(os.path.dirname(dst) or '.', exist_ok=True)
        res = proc.process(src, dst, engine)
        logger.log(src, res['status'], res.get('hits', 0), res.get('reason', ''))
    except SkipFile as e:
        logger.log(src, 'skipped', reason=str(e))
    except ProcessError as e:
        # 文件损坏/打不开：算失败，reason 已是可读中文描述
        logger.log(src, 'failed', reason=str(e))
    except Exception as e:
        logger.log(src, 'failed', reason=f'{type(e).__name__}: {e}')


def process_batch(src_path, out_dir, engine, logger=None, progress_cb=None):
    """处理单文件或文件夹，保留相对目录结构输出到 out_dir。

    progress_cb(done, total, current_file) 可选回调。
    返回 logger。
    """
    if logger is None:
        logger = Logger()
    src_path = os.path.abspath(src_path)
    out_dir = os.path.abspath(out_dir)
    if os.path.isfile(src_path):
        files = [src_path]
        base = os.path.dirname(src_path)
    elif os.path.isdir(src_path):
        files = []
        for root, _, fns in os.walk(src_path):
            for fn in fns:
                files.append(os.path.join(root, fn))
        base = src_path
    else:
        # 路径不存在时若放任 os.walk 走空，会「静默完成」，用户误以为已脱敏
        raise ProcessError(f'输入路径不存在: {src_path}')
    total = len(files)
    used_dsts = set()
    for i, f in enumerate(files, 1):
        rel = os.path.relpath(f, base)
        dst_rel = _desensitize_rel_path(rel, engine)
        dst = _unique_dst(os.path.join(out_dir, dst_rel), used_dsts)
        process_one(f, dst, engine, logger)
        if progress_cb:
            progress_cb(i, total, f)
    return logger
