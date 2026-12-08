"""处理器与批量调度单测：PDF 同行跨 span、XLSX 畸形 zip 兜底、文件名脱敏与防重名。"""
import os
import sys
import tempfile
import unittest
import zipfile

import openpyxl
import pymupdf

sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..', 'src'))

from desensitize.batch import process_batch
from desensitize.engine import Engine
from desensitize.processors.pdf_proc import PdfProcessor
from desensitize.processors.xlsx_proc import XlsxProcessor


class TestProcessorsAndBatch(unittest.TestCase):
    def setUp(self):
        self.eng = Engine([
            {'alias': '甲辰科技（深圳）有限公司', 'code': 'A-深'},
            {'alias': '甲辰科技', 'code': 'A-简'},
        ])

    def test_pdf_same_line_cross_span(self):
        # 同一行内的公司全称被拆成两个 span（模拟局部加粗/不同字距）
        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, 'in.pdf')
            dst = os.path.join(tmp, 'out.pdf')
            doc = pymupdf.open()
            page = doc.new_page()
            # 故意分两次写入同一基线，形成同行两个紧邻 span
            page.insert_text((50, 100), '甲方：甲辰科技（深圳）',
                             fontname='china-s', fontsize=12)
            w = pymupdf.Font('china-s').text_length('甲方：甲辰科技（深圳）', 12)
            page.insert_text((50 + w, 100), '有限公司签署',
                             fontname='china-s', fontsize=12)
            doc.save(src)
            doc.close()

            res = PdfProcessor().process(src, dst, self.eng)
            self.assertEqual(res['status'], 'ok')
            self.assertGreaterEqual(res['hits'], 1)

            out_doc = pymupdf.open(dst)
            text = out_doc[0].get_text()
            out_doc.close()
            self.assertIn('A-深', text)
            self.assertNotIn('甲辰科技', text)

    def test_xlsx_tolerant_zip_normalization(self):
        # 模拟不规范 xlsx：zip 内路径含反斜杠且 [Content_Types].xml 大小写不一致
        with tempfile.TemporaryDirectory() as tmp:
            good = os.path.join(tmp, 'good.xlsx')
            bad = os.path.join(tmp, 'bad.xlsx')
            dst = os.path.join(tmp, 'out.xlsx')

            wb = openpyxl.Workbook()
            ws = wb.active
            ws['A1'] = '客户：甲辰科技（深圳）有限公司'
            wb.save(good)

            with zipfile.ZipFile(good, 'r') as zin, \
                 zipfile.ZipFile(bad, 'w', zipfile.ZIP_DEFLATED) as zout:
                for info in zin.infolist():
                    data = zin.read(info.filename)
                    name = info.filename.replace('/', '\\')
                    if name == '[Content_Types].xml':
                        name = '[Content_types].xml'
                    zout.writestr(name, data)

            res = XlsxProcessor().process(bad, dst, self.eng)
            self.assertEqual(res['status'], 'ok')
            self.assertEqual(res['hits'], 1)
            out_wb = openpyxl.load_workbook(dst)
            self.assertEqual(out_wb.active['A1'].value, '客户：A-深')

    def test_batch_filename_desensitize_collision_and_temp_skip(self):
        with tempfile.TemporaryDirectory() as tmp:
            src_dir = os.path.join(tmp, 'in')
            sub_dir = os.path.join(src_dir, '甲辰科技（深圳）有限公司_资料')
            out_dir = os.path.join(tmp, 'out')
            os.makedirs(sub_dir)

            f1 = os.path.join(sub_dir, '甲辰科技（深圳）有限公司_报告.txt')
            f2 = os.path.join(sub_dir, '甲辰科技_报告.txt')
            # 两个文件脱敏后若不区分都会叫 A-深_报告.txt? 这里 f1->A-深_报告, f2->A-简_报告;
            # 再加一个会和 f1 撞名的文件（大小写不同）
            f3 = os.path.join(sub_dir, '甲辰科技（深圳）有限公司_报告2.txt')
            eng = Engine([
                {'alias': '甲辰科技（深圳）有限公司', 'code': 'A-深'},
                {'alias': '甲辰科技', 'code': 'A-深'},
            ])
            for p in (f1, f2, f3):
                with open(p, 'w', encoding='utf-8') as fh:
                    fh.write('甲辰科技')
            # Office 临时锁文件应被跳过
            with open(os.path.join(sub_dir, '~$临时.xlsx'), 'wb') as fh:
                fh.write(b'not-a-zip')

            logger = process_batch(src_dir, out_dir, eng)
            statuses = {os.path.basename(r['path']): r['status']
                        for r in logger.records}
            self.assertEqual(statuses['~$临时.xlsx'], 'skipped')

            expected_dir = os.path.join(out_dir, 'A-深_资料')
            self.assertTrue(os.path.isdir(expected_dir))
            files = sorted(os.listdir(expected_dir))
            self.assertEqual(files, ['A-深_报告.txt', 'A-深_报告2.txt', 'A-深_报告_1.txt'])


if __name__ == '__main__':
    unittest.main()
