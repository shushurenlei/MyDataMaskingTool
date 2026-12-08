"""数据分级、离线中文人名识别、一级可逆脱敏（含 PDF/XLSX）与一键还原单测。"""
import os
import sys
import tempfile
import unittest

import openpyxl
import pymupdf

sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..', 'src'))

from desensitize.engine import Engine
from desensitize.mapping import load_config, rules_for_level
from desensitize.ner import NameMasker
from desensitize.processors.pdf_proc import PdfProcessor
from desensitize.processors.xlsx_proc import XlsxProcessor, inspect_xlsx_headers
from desensitize.reversible import (SensitiveMasker, build_restore_engine,
                                    load_key_file, save_key_file)

FIXTURE = os.path.join(os.path.dirname(__file__), 'fixtures', 'rules.test.json')


class TestClassificationAndRestore(unittest.TestCase):
    def test_level3_only_company_names(self):
        tables, pan = load_config(FIXTURE)
        # 构造模拟 banks 与 others
        tables['banks'] = [{'account': '6222021234567890123', 'code': 'YH-1'}]
        tables['others'] = [{'text': '张三', 'code': 'R-1'}]
        eng3 = Engine(rules_for_level(tables, pan, level=3))
        out = eng3.apply('甲辰科技（深圳）有限公司 经办人张三 账号6222021234567890123')
        self.assertIn('A-深', out)
        self.assertIn('张三', out)
        self.assertIn('6222021234567890123', out)

    def test_level2_auto_ner_person_names(self):
        rules = [{'alias': '甲辰科技', 'code': 'A-深'}]
        eng2 = Engine(rules, name_masker=NameMasker())
        out = eng2.apply('甲辰科技经办人王小明与李建国签字，人民币合计100元。')
        self.assertIn('A-深', out)
        self.assertNotIn('王小明', out)
        self.assertNotIn('李建国', out)
        self.assertIn('人物_001', out)
        self.assertIn('人物_002', out)
        # 财务词不被误判为人名
        self.assertIn('人民币', out)
        # 同一人名重复出现保持同一代号
        out2 = eng2.apply('王小明复核')
        self.assertEqual(out2, '人物_001复核')

    def test_level1_pdf_and_xlsx_reversible_and_restore(self):
        masker = SensitiveMasker(custom_fields=['ORD-2026'])
        name_masker = NameMasker()
        eng1 = Engine([{'alias': '甲辰科技', 'code': 'A-深'}],
                      sensitive_masker=masker, name_masker=name_masker)

        with tempfile.TemporaryDirectory() as tmp:
            # 1) PDF 一级脱敏与还原
            src_pdf = os.path.join(tmp, '流水.pdf')
            masked_pdf = os.path.join(tmp, '流水_脱敏.pdf')
            restored_pdf = os.path.join(tmp, '流水_还原.pdf')
            doc = pymupdf.open()
            page = doc.new_page()
            page.insert_text(
                (40, 80),
                '甲辰科技 客户王小明 手机13812345678 订单ORD-2026-01',
                fontname='china-s', fontsize=11)
            doc.save(src_pdf)
            doc.close()

            res_pdf = PdfProcessor().process(src_pdf, masked_pdf, eng1)
            self.assertEqual(res_pdf['status'], 'ok')
            m_doc = pymupdf.open(masked_pdf)
            m_txt = m_doc[0].get_text()
            m_doc.close()
            self.assertIn('A-深', m_txt)
            self.assertNotIn('13812345678', m_txt)
            self.assertNotIn('王小明', m_txt)
            self.assertNotIn('ORD-2026', m_txt)

            # 2) XLSX 按列自定义脱敏
            src_xlsx = os.path.join(tmp, '银行流水.xlsx')
            masked_xlsx = os.path.join(tmp, '银行流水_脱敏.xlsx')
            restored_xlsx = os.path.join(tmp, '银行流水_还原.xlsx')
            wb = openpyxl.Workbook()
            ws = wb.active
            ws.append(['户名', '卡号', '交易金额'])
            ws.append(['王小明', '6222021234567890123', 8888.5])
            wb.save(src_xlsx)

            self.assertEqual(inspect_xlsx_headers(src_xlsx), ['户名', '卡号', '交易金额'])
            eng1.column_rules = {'户名': 'reversible', '卡号': 'mask_last4', '交易金额': 'keep'}
            XlsxProcessor().process(src_xlsx, masked_xlsx, eng1)
            m_wb = openpyxl.load_workbook(masked_xlsx)
            m_ws = m_wb.active
            self.assertTrue(str(m_ws['A2'].value).startswith('户名_'))
            self.assertTrue(str(m_ws['B2'].value).endswith('(尾号0123)'))
            self.assertEqual(m_ws['C2'].value, 8888.5)

            # 3) 保存还原钥匙并一键还原 PDF 与 XLSX
            key_path = os.path.join(tmp, '还原钥匙.json')
            save_key_file(key_path, eng1.export_key_map())
            restore_eng = build_restore_engine(load_key_file(key_path))

            PdfProcessor().process(masked_pdf, restored_pdf, restore_eng)
            r_doc = pymupdf.open(restored_pdf)
            r_txt = r_doc[0].get_text()
            r_doc.close()
            self.assertIn('13812345678', r_txt)
            self.assertIn('王小明', r_txt)
            self.assertIn('ORD-2026', r_txt)

            XlsxProcessor().process(masked_xlsx, restored_xlsx, restore_eng)
            r_wb = openpyxl.load_workbook(restored_xlsx)
            r_ws = r_wb.active
            self.assertEqual(r_ws['A2'].value, '王小明')
            self.assertEqual(r_ws['B2'].value, '6222021234567890123')
            self.assertEqual(r_ws['C2'].value, 8888.5)


if __name__ == '__main__':
    unittest.main()
