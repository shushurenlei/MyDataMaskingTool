use jieba_rs::Jieba;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

static JIEBA: OnceLock<Jieba> = OnceLock::new();
static SINGLE_SURNAMES: OnceLock<HashSet<char>> = OnceLock::new();
static COMPOUND_SURNAMES: OnceLock<HashSet<&'static str>> = OnceLock::new();
static NON_NAME_WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();

fn jieba() -> &'static Jieba {
    JIEBA.get_or_init(Jieba::new)
}

fn single_surnames() -> &'static HashSet<char> {
    SINGLE_SURNAMES.get_or_init(|| {
        "赵钱孙李周吴郑王冯陈褚卫蒋沈韩杨朱秦尤许何吕施张孔曹严华金魏陶姜\
         戚谢邹喻柏水窦章云苏潘葛奚范彭郎鲁韦昌马苗凤花方俞任袁柳酆鲍史唐\
         费廉岑薛雷贺倪汤滕殷罗毕郝邬安常乐于时傅皮卞齐康伍余元卜顾孟平黄\
         和穆萧尹姚邵湛汪祁毛禹狄米贝明臧计伏成戴谈宋茅庞熊纪舒屈项祝董梁\
         杜阮蓝闵席季麻强贾路娄危江童颜郭梅盛林刁钟徐邱骆高夏蔡田樊胡凌霍\
         虞万支柯昝管卢莫经房裘缪干解应宗丁宣贲邓郁单杭洪包诸左石崔吉钮龚\
         程嵇邢滑裴陆荣翁荀羊於惠甄曲家封芮羿储靳汲邴糜松井段富巫乌焦巴弓\
         牧隗山谷车侯宓蓬全郗班仰秋仲伊宫宁仇栾暴甘钭厉戎祖武符刘景詹束龙\
         叶幸司韶郜黎蓟薄印宿白怀蒲邰从鄂索咸籍赖卓蔺屠蒙池乔阴郁胥能苍双\
         闻莘党翟谭贡劳逄姬申扶堵冉宰郦雍却璩桑桂濮牛寿通边扈燕冀郏浦尚农\
         温别庄晏柴瞿阎充慕连茹习宦艾鱼容向古易慎戈廖庾终暨居衡步都耿满弘\
         匡国文寇广禄阙东欧殳沃利蔚越夔隆师巩厍聂晁勾敖融冷訾辛阚那简饶空\
         曾毋沙乜养鞠须丰巢关蒯相查后荆红游竺权逯盖益桓公肖覃麦"
            .chars()
            .collect()
    })
}

fn compound_surnames() -> &'static HashSet<&'static str> {
    COMPOUND_SURNAMES.get_or_init(|| {
        [
            "欧阳", "太史", "端木", "上官", "司马", "东方", "独孤", "南宫", "万俟", "闻人",
            "夏侯", "诸葛", "尉迟", "公羊", "赫连", "澹台", "皇甫", "宗政", "濮阳", "公冶",
            "太叔", "申屠", "公孙", "慕容", "仲孙", "钟离", "长孙", "宇文", "司徒", "鲜于",
            "司空", "闾丘", "子车", "亓官", "司寇", "巫马", "公西", "颛孙", "壤驷", "公良",
            "漆雕", "乐正", "宰父", "谷梁", "拓跋", "夹谷", "轩辕", "令狐", "段干", "百里",
            "呼延", "东郭", "南门", "羊舌", "微生", "左丘", "西门", "第五", "南荣", "东里",
            "东宫", "仲长", "即墨", "达奚", "褚师",
        ]
        .into_iter()
        .collect()
    })
}

fn non_name_words() -> &'static HashSet<&'static str> {
    NON_NAME_WORDS.get_or_init(|| {
        [
            "人民币", "美元", "欧元", "港币", "日元", "银行", "开户行", "支行", "分行",
            "公司", "集团", "有限", "股份", "科技", "网络", "财务", "审计", "内审",
            "法人", "代表", "董事", "总经理", "经理", "总监", "主管", "会计", "出纳",
            "甲方", "乙方", "丙方", "丁方", "客户", "供应商", "收款方", "付款方",
            "收款人", "付款人", "经办人", "审批人", "复核人", "制单人", "联系人",
            "账户", "账号", "卡号", "流水", "明细", "余额", "金额", "合计", "小计",
            "总计", "日期", "时间", "备注", "摘要", "用途", "状态", "编号", "单号",
            "订单", "合同", "协议", "报告", "纪要", "说明", "清单", "通知", "附件",
            "签字", "盖章", "公章", "中国", "深圳", "北京", "上海", "广州", "成都",
            "南京", "武汉", "江苏", "宿迁", "新沂", "徐州", "香港", "万元", "亿元",
            "成功", "失败", "未知", "其他", "以上", "以下", "本年", "本期", "上期",
            "年末", "年初", "期末", "期初", "资产", "负债", "权益", "收入", "成本",
            "费用", "利润", "现金", "应收", "应付", "预收", "预付",
        ]
        .into_iter()
        .collect()
    })
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

pub fn is_likely_chinese_name(word: &str, whitelist: &HashSet<String>) -> bool {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() < 2 || chars.len() > 4 {
        return false;
    }
    if !chars.iter().all(|&c| is_cjk(c)) {
        return false;
    }
    if non_name_words().contains(word) || whitelist.contains(word) {
        return false;
    }
    if chars.len() >= 3 {
        let prefix2: String = chars[..2].iter().collect();
        if compound_surnames().contains(prefix2.as_str()) {
            return true;
        }
    }
    chars.len() <= 3 && single_surnames().contains(&chars[0])
}

pub fn extract_names(text: &str, whitelist: &HashSet<String>) -> Vec<(usize, usize, String)> {
    if text.is_empty() {
        return Vec::new();
    }
    let tags = jieba().tag(text, true);
    let mut hits = Vec::new();
    let mut byte_pos = 0;
    for t in tags {
        let len = t.word.len();
        let end = byte_pos + len;
        if matches!(t.tag, "nr" | "nrfg" | "nrt") && is_likely_chinese_name(t.word, whitelist) {
            hits.push((byte_pos, end, t.word.to_string()));
        }
        byte_pos = end;
    }
    hits
}

struct MaskState {
    name_to_code: HashMap<String, String>,
    code_to_name: HashMap<String, String>,
    seq: usize,
}

pub struct NameMasker {
    prefix: String,
    whitelist: HashSet<String>,
    state: Mutex<MaskState>,
}

impl NameMasker {
    pub fn new(whitelist: Vec<String>) -> Self {
        Self {
            prefix: "人物_".to_string(),
            whitelist: whitelist.into_iter().collect(),
            state: Mutex::new(MaskState {
                name_to_code: HashMap::new(),
                code_to_name: HashMap::new(),
                seq: 0,
            }),
        }
    }

    pub fn code_for(&self, name: &str) -> String {
        let mut st = self.state.lock().unwrap();
        if let Some(c) = st.name_to_code.get(name) {
            return c.clone();
        }
        st.seq += 1;
        let code = format!("{}{:03}", self.prefix, st.seq);
        st.name_to_code.insert(name.to_string(), code.clone());
        st.code_to_name.insert(code.clone(), name.to_string());
        code
    }

    pub fn apply(&self, text: &str) -> String {
        let hits = extract_names(text, &self.whitelist);
        if hits.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (start, end, name) in hits {
            out.push_str(&text[last..start]);
            out.push_str(&self.code_for(&name));
            last = end;
        }
        out.push_str(&text[last..]);
        out
    }

    pub fn hit_count(&self, text: &str) -> usize {
        extract_names(text, &self.whitelist).len()
    }

    pub fn key_map(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().code_to_name.clone()
    }
}
