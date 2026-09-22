"""引擎正确性单测：长串优先、大小写不敏感、不二次误命中、泛称归属。

用 tests/fixtures/rules.test.json（虚构公司名）而非真实映射表 ——
真实映射表是敏感数据、不入库，测试必须能脱离它独立跑。
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..', 'src'))

from desensitize.engine import Engine
from desensitize.mapping import load_pan_alias_code, load_rows, rows_to_engine_rules

FIXTURE = os.path.join(os.path.dirname(__file__), 'fixtures', 'rules.test.json')


class TestEngine(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = load_rows(FIXTURE)
        cls.pan = load_pan_alias_code(FIXTURE)
        cls.eng = Engine(rows_to_engine_rules(cls.rows, cls.pan))

    def test_long_alias_priority(self):
        # 分公司全称长于母公司全称，应整体命中分公司代号，不被母公司代号污染
        out = self.eng.apply('甲辰科技（深圳）有限公司南山分公司')
        self.assertIn('F-南山', out)
        self.assertNotIn('A-深', out)
        self.assertNotIn('A-控', out)

    def test_case_insensitive(self):
        out = self.eng.apply('zeta pay (hong kong) limited 与 ZETA PAY (HONG KONG) LIMITED')
        self.assertEqual(out, 'C-港 与 C-港')

    def test_no_second_hit(self):
        # re.sub 不回扫：替换出的代号即使含某 alias 子串也不会被二次替换
        fake = [{'alias': 'ab', 'code': 'X'}, {'alias': 'a', 'code': 'abX'}]
        e = Engine(fake)
        self.assertEqual(e.apply('ab'), 'X')      # 长串优先
        self.assertEqual(e.apply('a'), 'abX')     # 代号含 'ab'，不二次变 X

    def test_short_alias_split_by_slash(self):
        # 公司简称按 '/' 拆分，每段各自成别名
        self.assertEqual(self.eng.apply('甲辰科技'), 'A-深')

    def test_pan_alias_takes_configured_code(self):
        # 泛称横跨多行、代号不同时，取配置指定的代表代号
        self.assertEqual(self.eng.apply('乙巳'), 'B-数')
        self.assertEqual(self.eng.apply('乙巳体系'), 'B-数体系')
        self.assertEqual(self.eng.apply('甲辰'), 'A-控')

    def test_pan_alias_absent_falls_back_to_first(self):
        # 配置里没有 pan_alias_code 时，退回「取首次出现的代号」
        rules = rows_to_engine_rules(self.rows, {})
        self.assertEqual(Engine(rules).apply('乙巳'), 'B-京')   # 首个出现的是 B-京

    def test_full_name_unaffected_by_pan(self):
        # 泛称消歧不影响全称各自映射
        self.assertIn('B-京', self.eng.apply('乙巳数据科技（北京）有限公司'))

    def test_empty(self):
        self.assertEqual(self.eng.apply(''), '')
        self.assertIsNone(self.eng.apply(None))


if __name__ == '__main__':
    unittest.main()