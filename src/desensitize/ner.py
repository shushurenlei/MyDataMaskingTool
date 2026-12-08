"""离线中文人名识别（基于 jieba.posseg + 姓氏与业务词白名单过滤）。

用于在映射表未覆盖的情况下，自动识别文档中出现的普通中文人名。
"""
import logging

import jieba
import jieba.posseg as pseg

jieba.setLogLevel(logging.WARNING)

# 常见中文单姓（覆盖绝大多数中文姓名，降低普通名词被误判为 nr 的概率）
_SINGLE_SURNAMES = set(
    '赵钱孙李周吴郑王冯陈褚卫蒋沈韩杨朱秦尤许何吕施张孔曹严华金魏陶姜'
    '戚谢邹喻柏水窦章云苏潘葛奚范彭郎鲁韦昌马苗凤花方俞任袁柳酆鲍史唐'
    '费廉岑薛雷贺倪汤滕殷罗毕郝邬安常乐于时傅皮卞齐康伍余元卜顾孟平黄'
    '和穆萧尹姚邵湛汪祁毛禹狄米贝明臧计伏成戴谈宋茅庞熊纪舒屈项祝董梁'
    '杜阮蓝闵席季麻强贾路娄危江童颜郭梅盛林刁钟徐邱骆高夏蔡田樊胡凌霍'
    '虞万支柯昝管卢莫经房裘缪干解应宗丁宣贲邓郁单杭洪包诸左石崔吉钮龚'
    '程嵇邢滑裴陆荣翁荀羊於惠甄曲家封芮羿储靳汲邴糜松井段富巫乌焦巴弓'
    '牧隗山谷车侯宓蓬全郗班仰秋仲伊宫宁仇栾暴甘钭厉戎祖武符刘景詹束龙'
    '叶幸司韶郜黎蓟薄印宿白怀蒲邰从鄂索咸籍赖卓蔺屠蒙池乔阴郁胥能苍双'
    '闻莘党翟谭贡劳逄姬申扶堵冉宰郦雍却璩桑桂濮牛寿通边扈燕冀郏浦尚农'
    '温别庄晏柴瞿阎充慕连茹习宦艾鱼容向古易慎戈廖庾终暨居衡步都耿满弘'
    '匡国文寇广禄阙东欧殳沃利蔚越夔隆师巩厍聂晁勾敖融冷訾辛阚那简饶空'
    '曾毋沙乜养鞠须丰巢关蒯相查后荆红游竺权逯盖益桓公'
    '肖谭覃麦黎韦廖卢莫韦蓝蒙覃农'
)

_COMPOUND_SURNAMES = (
    '欧阳', '太史', '端木', '上官', '司马', '东方', '独孤', '南宫', '万俟',
    '闻人', '夏侯', '诸葛', '尉迟', '公羊', '赫连', '澹台', '皇甫', '宗政',
    '濮阳', '公冶', '太叔', '申屠', '公孙', '慕容', '仲孙', '钟离', '长孙',
    '宇文', '司徒', '鲜于', '司空', '闾丘', '子车', '亓官', '司寇', '巫马',
    '公西', '颛孙', '壤驷', '公良', '漆雕', '乐正', '宰父', '谷梁', '拓跋',
    '夹谷', '轩辕', '令狐', '段干', '百里', '呼延', '东郭', '南门', '羊舌',
    '微生', '公户', '公玉', '公仪', '梁丘', '公仲', '公上', '公门', '公山',
    '公坚', '左丘', '公伯', '西门', '公祖', '第五', '公乘', '贯丘', '公皙',
    '南荣', '东里', '东宫', '仲长', '子书', '子桑', '即墨', '达奚', '褚师',
)

# 财务/内审文档高频误判词黑名单（即使被 jieba 标为 nr 也不视作人名）
_NON_NAME_WORDS = {
    '人民币', '美元', '欧元', '港币', '日元', '银行', '开户行', '支行', '分行',
    '公司', '集团', '有限', '股份', '科技', '网络', '财务', '审计', '内审',
    '法人', '代表', '董事', '总经理', '经理', '总监', '主管', '会计', '出纳',
    '甲方', '乙方', '丙方', '丁方', '客户', '供应商', '收款方', '付款方',
    '收款人', '付款人', '经办人', '审批人', '复核人', '制单人', '联系人',
    '账户', '账号', '卡号', '流水', '明细', '余额', '金额', '合计', '小计',
    '总计', '日期', '时间', '备注', '摘要', '用途', '状态', '编号', '单号',
    '订单', '合同', '协议', '报告', '纪要', '说明', '清单', '通知', '附件',
    '签字', '盖章', '公章', '中国', '深圳', '北京', '上海', '广州', '成都',
    '南京', '武汉', '江苏', '宿迁', '新沂', '徐州', '香港', '万元', '亿元',
    '成功', '失败', '未知', '其他', '以上', '以下', '本年', '本期', '上期',
    '年末', '年初', '期末', '期初', '资产', '负债', '权益', '收入', '成本',
    '费用', '利润', '现金', '应收', '应付', '预收', '预付',
}

_WARMED = False


def _ensure_init():
    global _WARMED
    if not _WARMED:
        jieba.initialize()
        _WARMED = True


def _is_cjk(ch):
    return '\u4e00' <= ch <= '\u9fff'


def is_likely_chinese_name(word, whitelist=None):
    """判断分词结果是否像合法中文人名（2-4字纯汉字、合法姓氏开头、不在排除词表）。"""
    if not word or not (2 <= len(word) <= 4):
        return False
    if not all(_is_cjk(c) for c in word):
        return False
    if word in _NON_NAME_WORDS:
        return False
    if whitelist and word in whitelist:
        return False
    if len(word) >= 3 and word[:2] in _COMPOUND_SURNAMES:
        return True
    if len(word) <= 3 and word[0] in _SINGLE_SURNAMES:
        return True
    return False


def extract_names(text, whitelist=None):
    """从文本中按出现顺序提取疑似中文人名（去重前按原文出现位置返回 [(start, end, name)]）。"""
    if not text:
        return []
    _ensure_init()
    hits = []
    pos = 0
    for word, flag in pseg.cut(text):
        end = pos + len(word)
        if flag in ('nr', 'nrfg', 'nrt') and is_likely_chinese_name(word, whitelist):
            hits.append((pos, end, word))
        pos = end
    return hits


class NameMasker:
    """将识别到的普通人名映射为统一代号（同批内同名同码）。"""

    def __init__(self, prefix='人物_', whitelist=None):
        self.prefix = prefix
        self.whitelist = set(whitelist or ())
        self._name_to_code = {}
        self._code_to_name = {}
        self._seq = 0

    def code_for(self, name):
        if name not in self._name_to_code:
            self._seq += 1
            code = f'{self.prefix}{self._seq:03d}'
            self._name_to_code[name] = code
            self._code_to_name[code] = name
        return self._name_to_code[name]

    def apply(self, text):
        if not text:
            return text
        hits = extract_names(text, self.whitelist)
        if not hits:
            return text
        out = []
        last = 0
        for start, end, name in hits:
            out.append(text[last:start])
            out.append(self.code_for(name))
            last = end
        out.append(text[last:])
        return ''.join(out)

    def hit_count(self, text):
        return len(extract_names(text, self.whitelist))

    def key_map(self):
        """返回 {代号: 原人名}。"""
        return dict(self._code_to_name)
