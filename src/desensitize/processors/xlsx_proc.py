"""Excel .xlsx 处理器：遍历所有 sheet 单元格，对字符串值替换。

公式单元格(以 = 开头)跳过，避免破坏公式。
"""
import openpyxl

from .base import Processor, ProcessError, SkipFile


class XlsxProcessor(Processor):
    extensions = ('.xlsx',)

    def process(self, src, dst, engine):
        try:
            wb = openpyxl.load_workbook(src)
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
