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


class XlsxProcessor(Processor):
    extensions = ('.xlsx',)

    def process(self, src, dst, engine):
        try:
            wb = _load_workbook_tolerant(src)
        except Exception as e:
            raise ProcessError(f'无法解析 xlsx: {e}')
        hits = 0
        for ws in wb.worksheets:
            for row in ws.iter_rows():
                for cell in row:
                    if not isinstance(cell.value, str):
                        continue
                    if cell.value.startswith('='):
                        continue  # 跳过公式
                    hits += engine.hit_count(cell.value)
                    cell.value = engine.apply(cell.value)
        wb.save(dst)
        return {'status': 'ok', 'hits': hits, 'reason': ''}
