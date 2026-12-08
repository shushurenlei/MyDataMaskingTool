"""Excel .xlsx 处理器：遍历所有 sheet 单元格，对字符串值替换。

公式单元格(以 = 开头)跳过，避免破坏公式。
"""
import io
import zipfile

import openpyxl

from .base import Processor, ProcessError, SkipFile


def _normalize_xlsx_zip(src):
    """修复不规范 xlsx 压缩包（反斜杠、前导斜杠、大小写或外层套壳目录）。"""
    with zipfile.ZipFile(src, 'r') as zin:
        items = [(info, zin.read(info.filename)) for info in zin.infolist()
                 if not info.is_dir()]
    if not items:
        return None
    normed = []
    for info, data in items:
        name = info.filename.replace('\\', '/').lstrip('/')
        normed.append((name, data))
    names_lower = {n.lower() for n, _ in normed}
    if '[content_types].xml' not in names_lower:
        # 若整包多套了一层目录，剥掉公共顶层目录
        prefixes = {n.split('/', 1)[0] for n, _ in normed if '/' in n}
        if len(prefixes) == 1 and all('/' in n for n, _ in normed):
            normed = [(n.split('/', 1)[1], d) for n, d in normed]
            names_lower = {n.lower() for n, _ in normed}
    if '[content_types].xml' not in names_lower:
        return None
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w', zipfile.ZIP_DEFLATED) as zout:
        for name, data in normed:
            if name.lower() == '[content_types].xml':
                name = '[Content_Types].xml'
            zout.writestr(name, data)
    buf.seek(0)
    return buf


def _load_workbook_tolerant(src):
    try:
        return openpyxl.load_workbook(src)
    except KeyError as orig_err:
        if zipfile.is_zipfile(src):
            buf = _normalize_xlsx_zip(src)
            if buf is not None:
                return openpyxl.load_workbook(buf)
        raise orig_err


def inspect_xlsx_headers(src):
    """读取 xlsx 首行表头列名（去重保序），供一级保密按列自定义脱敏用。"""
    wb = _load_workbook_tolerant(src)
    seen = []
    for ws in wb.worksheets:
        for row in ws.iter_rows(min_row=1, max_row=1, values_only=True):
            for v in row:
                if v is None:
                    continue
                s = str(v).strip()
                if s and s not in seen:
                    seen.append(s)
    return seen


class XlsxProcessor(Processor):
    extensions = ('.xlsx',)

    def process(self, src, dst, engine):
        try:
            wb = _load_workbook_tolerant(src)
        except Exception as e:
            raise ProcessError(f'无法解析 xlsx: {e}')
        col_rules = getattr(engine, 'column_rules', None) or {}
        masker = getattr(engine, '_sensitive_masker', None)
        hits = 0
        for ws in wb.worksheets:
            headers = {}
            if col_rules:
                for col_idx, cell in enumerate(ws[1], 1):
                    if cell.value is not None:
                        headers[col_idx] = str(cell.value).strip()
            for r_idx, row in enumerate(ws.iter_rows(), 1):
                for c_idx, cell in enumerate(row, 1):
                    val = cell.value
                    if val is None:
                        continue
                    if isinstance(val, str) and val.startswith('='):
                        continue  # 跳过公式
                    if r_idx > 1 and col_rules and masker is not None:
                        col_name = headers.get(c_idx, '')
                        mode = col_rules.get(col_name, 'auto')
                        if mode == 'keep':
                            continue
                        if mode == 'reversible':
                            s = str(val).strip()
                            if s:
                                cell.value = masker.code_for(
                                    s, prefix=f'{col_name}_' if col_name else '字段_')
                                hits += 1
                            continue
                        if mode == 'mask_last4':
                            s = str(val).strip()
                            if s:
                                cell.value = masker.mask_last4(
                                    s, prefix=f'{col_name}_' if col_name else '账号_')
                                hits += 1
                            continue
                    if not isinstance(val, str):
                        continue
                    hits += engine.hit_count(val)
                    cell.value = engine.apply(val)
        wb.save(dst)
        return {'status': 'ok', 'hits': hits, 'reason': ''}
