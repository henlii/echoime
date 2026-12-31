//! 中文标点与常用符号。
//!
//! 两块能力：
//! 1. `fullwidth_punct`：把 ASCII 标点换成中文标点（输入法里最常用的行为）
//! 2. `search`：按拼音/中文名前缀检索符号，供符号面板使用

/// 一个符号条目：展示文本 + 可检索的名字（拼音优先，也接受中文名）。
pub struct Symbol {
    pub text: &'static str,
    pub names: &'static [&'static str],
}

const fn s(text: &'static str, names: &'static [&'static str]) -> Symbol {
    Symbol { text, names }
}

/// 编号符号：展示文本、编号、拼音、中文名、类别名（拼音/中文）。
///
/// 名字里带上类别和编号（`quan6`、`圆圈6`），单打类别列出整组，打编号精确命中；
/// 也收「几号」的拼音（`liuhao`，打 `liu` 按前缀也找得到）。不收裸拼音（`liu`、`san`）和裸数字：
/// 表情面板的搜索把名字完全对上的符号排在 emoji 前面，收了它们，搜 san、shi、wu
/// 时一整页都是编号符号，emoji 被挤出去。
macro_rules! numbered {
    ($text:literal, $num:literal, $pinyin:literal, $cn:literal, $group:literal, $group_cn:literal) => {
        s(
            $text,
            &[
                $group,
                $group_cn,
                concat!($group, $num),
                concat!($group_cn, $num),
                concat!($pinyin, "hao"),
                $cn,
            ],
        )
    };
}

/// 内置符号表。名字用小写拼音，便于前缀检索。
pub const SYMBOLS: &[Symbol] = &[
    // 中文标点
    s("，", &["douhao", "逗号"]),
    s("。", &["juhao", "句号"]),
    s("、", &["dunhao", "顿号"]),
    s("；", &["fenhao", "分号"]),
    s("：", &["maohao", "冒号"]),
    s("？", &["wenhao", "问号"]),
    s("！", &["tanhao", "感叹号"]),
    s("“", &["yinhao", "引号", "zuoyinhao"]),
    s("”", &["yinhao", "引号", "youyinhao"]),
    s("‘", &["danyinhao"]),
    s("’", &["danyinhao"]),
    s("（", &["kuohao", "括号", "zuokuohao"]),
    s("）", &["kuohao", "括号", "youkuohao"]),
    s("【", &["fangkuohao", "方括号"]),
    s("】", &["fangkuohao", "方括号"]),
    s("《", &["shuminghao", "书名号"]),
    s("》", &["shuminghao", "书名号"]),
    s("〈", &["danshuminghao", "单书名号"]),
    s("〉", &["danshuminghao", "单书名号"]),
    s("「", &["zhijiaoyinhao", "直角引号"]),
    s("」", &["zhijiaoyinhao", "直角引号"]),
    s("『", &["shuangzhijiao", "双直角引号"]),
    s("』", &["shuangzhijiao", "双直角引号"]),
    s("〔", &["liujiaokuohao", "六角括号"]),
    s("〕", &["liujiaokuohao", "六角括号"]),
    s("——", &["pozhehao", "破折号"]),
    s("……", &["shengluehao", "省略号"]),
    s("…", &["shengluehao", "省略号"]),
    s("·", &["jianhaohao", "间隔号"]),
    s("～", &["bolanghao", "波浪号"]),
    s("※", &["mizihao", "米字号"]),
    // 货币
    s("￥", &["renminbi", "人民币", "yuan"]),
    s("＄", &["meiyuan", "美元"]),
    s("€", &["ouyuan", "欧元", "euro"]),
    s("£", &["yingbang", "英镑", "pound"]),
    s("¥", &["riyuan", "日元", "yen"]),
    s("¢", &["meifen", "美分", "cent"]),
    s("₩", &["hanbi", "hanyuan", "韩元", "won"]),
    s("₽", &["lubu", "卢布", "ruble"]),
    s("₹", &["lubi", "卢比", "rupee"]),
    s("₿", &["bitebi", "比特币", "bitcoin"]),
    s("％", &["baifenhao", "百分号"]),
    s("‰", &["qianfenhao"]),
    s("‱", &["wanfenhao"]),
    // 数学、单位
    s("℃", &["sheshidu", "摄氏度"]),
    s("℉", &["huashidu", "华氏度"]),
    s("±", &["zhengfuhao", "正负号"]),
    s("×", &["chenghao", "乘号"]),
    s("÷", &["chuhao", "除号"]),
    s("≈", &["yuedengyu", "约等于"]),
    s("≠", &["budengyu", "不等于"]),
    s("≤", &["xiaoyudengyu", "小于等于"]),
    s("≥", &["dayudengyu", "大于等于"]),
    s("≡", &["hengyu", "恒等于"]),
    s("≌", &["quandeng", "全等"]),
    s("∝", &["zhengbi", "正比"]),
    s("∞", &["wuqiong", "无穷"]),
    s("√", &["genhao", "根号"]),
    s("π", &["pai", "圆周率", "pi"]),
    s("∑", &["qiuhe", "求和", "sum"]),
    s("∏", &["qiuji", "求积", "product"]),
    s("∫", &["jifen", "积分", "integral"]),
    s("∮", &["quxianjifen", "曲线积分"]),
    s("∴", &["suoyi", "所以", "therefore"]),
    s("∵", &["yinwei", "因为", "because"]),
    s("∈", &["shuyu", "属于"]),
    s("∉", &["bushuyu", "不属于"]),
    s("∩", &["jiaojie", "交集"]),
    s("∪", &["bingji", "并集"]),
    s("∧", &["hequ", "合取"]),
    s("∨", &["xiqu", "析取"]),
    s("⊥", &["chuizhi", "垂直"]),
    s("∠", &["jiao", "角"]),
    s("∟", &["zhijiao", "直角"]),
    s("∥", &["pingxing", "平行"]),
    s("°", &["du", "度"]),
    s("½", &["erfenzhiyi", "二分之一"]),
    s("¼", &["sifenzhiyi", "四分之一"]),
    s("¾", &["sifenzhisan", "四分之三"]),
    // 带圈数字：⓪ U+24EA，①-⑳ U+2460..U+2473，㉑-㉟ U+3251..U+325F，㊱-㊿ U+32B1..U+32BF
    numbered!("⓪", "0", "ling", "零号", "quan", "圆圈"),
    numbered!("①", "1", "yi", "一号", "quan", "圆圈"),
    numbered!("②", "2", "er", "二号", "quan", "圆圈"),
    numbered!("③", "3", "san", "三号", "quan", "圆圈"),
    numbered!("④", "4", "si", "四号", "quan", "圆圈"),
    numbered!("⑤", "5", "wu", "五号", "quan", "圆圈"),
    numbered!("⑥", "6", "liu", "六号", "quan", "圆圈"),
    numbered!("⑦", "7", "qi", "七号", "quan", "圆圈"),
    numbered!("⑧", "8", "ba", "八号", "quan", "圆圈"),
    numbered!("⑨", "9", "jiu", "九号", "quan", "圆圈"),
    numbered!("⑩", "10", "shi", "十号", "quan", "圆圈"),
    numbered!("⑪", "11", "shiyi", "十一号", "quan", "圆圈"),
    numbered!("⑫", "12", "shier", "十二号", "quan", "圆圈"),
    numbered!("⑬", "13", "shisan", "十三号", "quan", "圆圈"),
    numbered!("⑭", "14", "shisi", "十四号", "quan", "圆圈"),
    numbered!("⑮", "15", "shiwu", "十五号", "quan", "圆圈"),
    numbered!("⑯", "16", "shiliu", "十六号", "quan", "圆圈"),
    numbered!("⑰", "17", "shiqi", "十七号", "quan", "圆圈"),
    numbered!("⑱", "18", "shiba", "十八号", "quan", "圆圈"),
    numbered!("⑲", "19", "shijiu", "十九号", "quan", "圆圈"),
    numbered!("⑳", "20", "ershi", "二十号", "quan", "圆圈"),
    numbered!("㉑", "21", "ershiyi", "二十一号", "quan", "圆圈"),
    numbered!("㉒", "22", "ershier", "二十二号", "quan", "圆圈"),
    numbered!("㉓", "23", "ershisan", "二十三号", "quan", "圆圈"),
    numbered!("㉔", "24", "ershisi", "二十四号", "quan", "圆圈"),
    numbered!("㉕", "25", "ershiwu", "二十五号", "quan", "圆圈"),
    numbered!("㉖", "26", "ershiliu", "二十六号", "quan", "圆圈"),
    numbered!("㉗", "27", "ershiqi", "二十七号", "quan", "圆圈"),
    numbered!("㉘", "28", "ershiba", "二十八号", "quan", "圆圈"),
    numbered!("㉙", "29", "ershijiu", "二十九号", "quan", "圆圈"),
    numbered!("㉚", "30", "sanshi", "三十号", "quan", "圆圈"),
    numbered!("㉛", "31", "sanshiyi", "三十一号", "quan", "圆圈"),
    numbered!("㉜", "32", "sanshier", "三十二号", "quan", "圆圈"),
    numbered!("㉝", "33", "sanshisan", "三十三号", "quan", "圆圈"),
    numbered!("㉞", "34", "sanshisi", "三十四号", "quan", "圆圈"),
    numbered!("㉟", "35", "sanshiwu", "三十五号", "quan", "圆圈"),
    numbered!("㊱", "36", "sanshiliu", "三十六号", "quan", "圆圈"),
    numbered!("㊲", "37", "sanshiqi", "三十七号", "quan", "圆圈"),
    numbered!("㊳", "38", "sanshiba", "三十八号", "quan", "圆圈"),
    numbered!("㊴", "39", "sanshijiu", "三十九号", "quan", "圆圈"),
    numbered!("㊵", "40", "sishi", "四十号", "quan", "圆圈"),
    numbered!("㊶", "41", "sishiyi", "四十一号", "quan", "圆圈"),
    numbered!("㊷", "42", "sishier", "四十二号", "quan", "圆圈"),
    numbered!("㊸", "43", "sishisan", "四十三号", "quan", "圆圈"),
    numbered!("㊹", "44", "sishisi", "四十四号", "quan", "圆圈"),
    numbered!("㊺", "45", "sishiwu", "四十五号", "quan", "圆圈"),
    numbered!("㊻", "46", "sishiliu", "四十六号", "quan", "圆圈"),
    numbered!("㊼", "47", "sishiqi", "四十七号", "quan", "圆圈"),
    numbered!("㊽", "48", "sishiba", "四十八号", "quan", "圆圈"),
    numbered!("㊾", "49", "sishijiu", "四十九号", "quan", "圆圈"),
    numbered!("㊿", "50", "wushi", "五十号", "quan", "圆圈"),
    // 实心带圈数字：⓿ U+24FF，❶-❿ U+2776..U+277F，⓫-⓴ U+24EB..U+24F4
    numbered!("⓿", "0", "ling", "零号", "quanxin", "实心圈"),
    numbered!("❶", "1", "yi", "一号", "quanxin", "实心圈"),
    numbered!("❷", "2", "er", "二号", "quanxin", "实心圈"),
    numbered!("❸", "3", "san", "三号", "quanxin", "实心圈"),
    numbered!("❹", "4", "si", "四号", "quanxin", "实心圈"),
    numbered!("❺", "5", "wu", "五号", "quanxin", "实心圈"),
    numbered!("❻", "6", "liu", "六号", "quanxin", "实心圈"),
    numbered!("❼", "7", "qi", "七号", "quanxin", "实心圈"),
    numbered!("❽", "8", "ba", "八号", "quanxin", "实心圈"),
    numbered!("❾", "9", "jiu", "九号", "quanxin", "实心圈"),
    numbered!("❿", "10", "shi", "十号", "quanxin", "实心圈"),
    numbered!("⓫", "11", "shiyi", "十一号", "quanxin", "实心圈"),
    numbered!("⓬", "12", "shier", "十二号", "quanxin", "实心圈"),
    numbered!("⓭", "13", "shisan", "十三号", "quanxin", "实心圈"),
    numbered!("⓮", "14", "shisi", "十四号", "quanxin", "实心圈"),
    numbered!("⓯", "15", "shiwu", "十五号", "quanxin", "实心圈"),
    numbered!("⓰", "16", "shiliu", "十六号", "quanxin", "实心圈"),
    numbered!("⓱", "17", "shiqi", "十七号", "quanxin", "实心圈"),
    numbered!("⓲", "18", "shiba", "十八号", "quanxin", "实心圈"),
    numbered!("⓳", "19", "shijiu", "十九号", "quanxin", "实心圈"),
    numbered!("⓴", "20", "ershi", "二十号", "quanxin", "实心圈"),
    // 括号数字：⑴-⒇ U+2474..U+2487
    numbered!("⑴", "1", "yi", "一号", "kuohao", "括号数字"),
    numbered!("⑵", "2", "er", "二号", "kuohao", "括号数字"),
    numbered!("⑶", "3", "san", "三号", "kuohao", "括号数字"),
    numbered!("⑷", "4", "si", "四号", "kuohao", "括号数字"),
    numbered!("⑸", "5", "wu", "五号", "kuohao", "括号数字"),
    numbered!("⑹", "6", "liu", "六号", "kuohao", "括号数字"),
    numbered!("⑺", "7", "qi", "七号", "kuohao", "括号数字"),
    numbered!("⑻", "8", "ba", "八号", "kuohao", "括号数字"),
    numbered!("⑼", "9", "jiu", "九号", "kuohao", "括号数字"),
    numbered!("⑽", "10", "shi", "十号", "kuohao", "括号数字"),
    numbered!("⑾", "11", "shiyi", "十一号", "kuohao", "括号数字"),
    numbered!("⑿", "12", "shier", "十二号", "kuohao", "括号数字"),
    numbered!("⒀", "13", "shisan", "十三号", "kuohao", "括号数字"),
    numbered!("⒁", "14", "shisi", "十四号", "kuohao", "括号数字"),
    numbered!("⒂", "15", "shiwu", "十五号", "kuohao", "括号数字"),
    numbered!("⒃", "16", "shiliu", "十六号", "kuohao", "括号数字"),
    numbered!("⒄", "17", "shiqi", "十七号", "kuohao", "括号数字"),
    numbered!("⒅", "18", "shiba", "十八号", "kuohao", "括号数字"),
    numbered!("⒆", "19", "shijiu", "十九号", "kuohao", "括号数字"),
    numbered!("⒇", "20", "ershi", "二十号", "kuohao", "括号数字"),
    // 带点数字：⒈-⒛ U+2488..U+249B
    numbered!("⒈", "1", "yi", "一号", "daidian", "带点数字"),
    numbered!("⒉", "2", "er", "二号", "daidian", "带点数字"),
    numbered!("⒊", "3", "san", "三号", "daidian", "带点数字"),
    numbered!("⒋", "4", "si", "四号", "daidian", "带点数字"),
    numbered!("⒌", "5", "wu", "五号", "daidian", "带点数字"),
    numbered!("⒍", "6", "liu", "六号", "daidian", "带点数字"),
    numbered!("⒎", "7", "qi", "七号", "daidian", "带点数字"),
    numbered!("⒏", "8", "ba", "八号", "daidian", "带点数字"),
    numbered!("⒐", "9", "jiu", "九号", "daidian", "带点数字"),
    numbered!("⒑", "10", "shi", "十号", "daidian", "带点数字"),
    numbered!("⒒", "11", "shiyi", "十一号", "daidian", "带点数字"),
    numbered!("⒓", "12", "shier", "十二号", "daidian", "带点数字"),
    numbered!("⒔", "13", "shisan", "十三号", "daidian", "带点数字"),
    numbered!("⒕", "14", "shisi", "十四号", "daidian", "带点数字"),
    numbered!("⒖", "15", "shiwu", "十五号", "daidian", "带点数字"),
    numbered!("⒗", "16", "shiliu", "十六号", "daidian", "带点数字"),
    numbered!("⒘", "17", "shiqi", "十七号", "daidian", "带点数字"),
    numbered!("⒙", "18", "shiba", "十八号", "daidian", "带点数字"),
    numbered!("⒚", "19", "shijiu", "十九号", "daidian", "带点数字"),
    numbered!("⒛", "20", "ershi", "二十号", "daidian", "带点数字"),
    // 罗马数字：Ⅰ-Ⅻ U+2160..U+216B，ⅰ-ⅻ U+2170..U+217B
    numbered!("Ⅰ", "1", "yi", "一号", "luoma", "罗马数字"),
    numbered!("Ⅱ", "2", "er", "二号", "luoma", "罗马数字"),
    numbered!("Ⅲ", "3", "san", "三号", "luoma", "罗马数字"),
    numbered!("Ⅳ", "4", "si", "四号", "luoma", "罗马数字"),
    numbered!("Ⅴ", "5", "wu", "五号", "luoma", "罗马数字"),
    numbered!("Ⅵ", "6", "liu", "六号", "luoma", "罗马数字"),
    numbered!("Ⅶ", "7", "qi", "七号", "luoma", "罗马数字"),
    numbered!("Ⅷ", "8", "ba", "八号", "luoma", "罗马数字"),
    numbered!("Ⅸ", "9", "jiu", "九号", "luoma", "罗马数字"),
    numbered!("Ⅹ", "10", "shi", "十号", "luoma", "罗马数字"),
    numbered!("Ⅺ", "11", "shiyi", "十一号", "luoma", "罗马数字"),
    numbered!("Ⅻ", "12", "shier", "十二号", "luoma", "罗马数字"),
    numbered!("ⅰ", "1", "yi", "一号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅱ", "2", "er", "二号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅲ", "3", "san", "三号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅳ", "4", "si", "四号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅴ", "5", "wu", "五号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅵ", "6", "liu", "六号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅶ", "7", "qi", "七号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅷ", "8", "ba", "八号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅸ", "9", "jiu", "九号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅹ", "10", "shi", "十号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅺ", "11", "shiyi", "十一号", "luomaxiao", "罗马数字小写"),
    numbered!("ⅻ", "12", "shier", "十二号", "luomaxiao", "罗马数字小写"),
    // 箭头
    s("→", &["youjiantou", "右箭头"]),
    s("←", &["zuojiantou", "左箭头"]),
    s("↑", &["shangjiantou", "上箭头"]),
    s("↓", &["xiajiantou", "下箭头"]),
    s("↔", &["shuangxiangjiantou", "双向箭头"]),
    s("↕", &["shangxiajiantou", "上下箭头"]),
    s("↖", &["zuoshangjiantou", "左上箭头"]),
    s("↗", &["youshangjiantou", "右上箭头"]),
    s("↙", &["zuoxiajiantou", "左下箭头"]),
    s("↘", &["youxiajiantou", "右下箭头"]),
    s("⇐", &["shuangzuojiantou", "双线左箭头"]),
    s("⇒", &["shuangyoujiantou", "双线右箭头"]),
    s("⇔", &["shuangxiangjiantou", "双线双向箭头"]),
    s("↵", &["huiche", "回车"]),
    s("↩", &["zuohuiche", "左回车"]),
    s("↪", &["youhuiche", "右回车"]),
    // 图形
    s("☆", &["xingxing", "星星"]),
    s("★", &["xingxing", "星星"]),
    s("✡", &["liujiaoxing", "六角星"]),
    s("○", &["yuanquan", "圆圈"]),
    s("●", &["yuanquan", "圆圈"]),
    s("◎", &["tongxinyuan", "同心圆"]),
    s("◉", &["shixinyuan", "实心圆"]),
    s("△", &["sanjiao", "三角"]),
    s("▲", &["sanjiao", "三角"]),
    s("▷", &["yousanjiao", "右三角"]),
    s("◁", &["zuosanjiao", "左三角"]),
    s("▽", &["daosanjiao", "倒三角"]),
    s("▼", &["daosanjiao", "倒三角"]),
    s("□", &["fangkuang", "方框"]),
    s("■", &["fangkuang", "方框"]),
    s("◇", &["lingxing", "菱形"]),
    s("◆", &["lingxing", "菱形"]),
    s("✓", &["gou", "对勾"]),
    s("✗", &["cha", "叉"]),
    s("☑", &["gouxuan", "勾选"]),
    s("☒", &["chaxuan", "叉选"]),
    s("☐", &["kongkuang", "空框"]),
    // 天气、花草
    s("☀", &["taiyang", "太阳", "sun"]),
    s("☁", &["yun", "云", "cloud"]),
    s("☂", &["yusan", "雨伞", "umbrella"]),
    s("☔", &["xiayu", "下雨", "rain"]),
    s("⛄", &["xueren", "雪人", "snowman"]),
    s("⚡", &["shandian", "闪电", "lightning"]),
    s("❄", &["xuehua", "雪花", "snowflake"]),
    s("❀", &["hua", "花"]),
    s("✿", &["hua", "花"]),
    // 音乐
    s("♩", &["yinfu", "音符", "note"]),
    s("♪", &["yinfu", "音符"]),
    s("♫", &["yinfu", "音符"]),
    s("♬", &["yinfu", "音符"]),
    s("♭", &["jiangyin", "降号", "flat"]),
    s("♮", &["huanyuan", "还原号", "natural"]),
    s("♯", &["shengyin", "升号", "sharp"]),
    // 扑克
    s("♠", &["heitao", "黑桃", "spade"]),
    s("♤", &["heitao", "黑桃"]),
    s("♥", &["hongxin", "红心", "heart"]),
    s("♡", &["hongxin", "红心"]),
    s("♣", &["meihua", "梅花", "club"]),
    s("♧", &["meihua", "梅花"]),
    s("♦", &["fangkuai", "方块", "diamond"]),
    s("♢", &["fangkuai", "方块"]),
    // 其他
    s("©", &["banquan", "版权", "copyright"]),
    s("®", &["zhuce", "注册商标", "registered"]),
    s("™", &["shangbiao", "商标", "trademark"]),
    s("☎", &["dianhua", "电话", "telephone"]),
    s("✉", &["youjian", "邮件", "mail"]),
    s("•", &["yuandian", "圆点", "bullet"]),
    s("′", &["fen", "分", "prime"]),
    s("″", &["miao", "秒", "doubleprime"]),
    s("¶", &["duanluo", "段落", "pilcrow"]),
    s("⌘", &["command", "命令键"]),
    s("§", &["duanluohao"]),
    s("№", &["bianhao"]),
];

/// ASCII 标点 -> 中文标点。未收录的返回 None。
///
/// `@ # % & *` 不收：邮箱、话题、百分比、Markdown 里都要半角，主流输入法也原样上屏。
/// `{ }` 照 macOS 自带拼音给直角引号「」。
pub fn fullwidth_punct(ascii: char) -> Option<&'static str> {
    let text = match ascii {
        ',' => "，",
        '.' => "。",
        '?' => "？",
        '!' => "！",
        ';' => "；",
        ':' => "：",
        '(' => "（",
        ')' => "）",
        '[' => "【",
        ']' => "】",
        '<' => "《",
        '>' => "》",
        '\\' => "、",
        '~' => "～",
        '`' => "·",
        '^' => "……",
        '_' => "——",
        '"' => "“",
        '\'' => "‘",
        '{' => "「",
        '}' => "」",
        '$' => "￥",
        _ => return None,
    };
    Some(text)
}

/// 自动配对：左标点的 ASCII 键给出的 `(左半边, 右半边)`，和 [`fullwidth_punct`] 一致。
pub fn auto_pair(ascii: char) -> Option<(char, char)> {
    Some(match ascii {
        '(' => ('（', '）'),
        '[' => ('【', '】'),
        '<' => ('《', '》'),
        '{' => ('「', '」'),
        '"' => ('“', '”'),
        '\'' => ('‘', '’'),
        _ => return None,
    })
}

/// 自动配对：右标点的 ASCII 键对应的右半边（跳过补好的那个时比对）。引号左右是同一个键。
pub fn closing_punct(ascii: char) -> Option<char> {
    Some(match ascii {
        ')' => '）',
        ']' => '】',
        '>' => '》',
        '}' => '」',
        '"' => '”',
        '\'' => '’',
        _ => return None,
    })
}

/// 标点样式：全角（中文标点）或半角（ASCII 原样上屏）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PunctStyle {
    Fullwidth,
    Halfwidth,
}

/// 按样式和光标前一个字符决定标点。返回 `None` 表示原样上屏这个 ASCII 字符。
///
/// - 半角样式：一律原样上屏
/// - 全角样式：数字后面的小数点、千分位、时间这些保持英文（3.14、20:22、3,000、50%）；
///   顿号、问号之类没有半角形态的照常换成中文标点（1、）
///
/// 引号左右交替的状态记在线程里（C 接口 `wowtype_punct` 用）；会话用 [`punct_with`]，各记各的。
pub fn punct(ascii: char, style: PunctStyle, prev: Option<char>) -> Option<&'static str> {
    QUOTE_OPEN.with(|state| {
        let mut quotes = state.get();
        let out = punct_with(ascii, style, prev, &mut quotes);
        state.set(quotes);
        out
    })
}

/// 数字后面仍保持半角的符号：小数、千分位、时间、范围、金额、幂、比较、下标。
/// 它们的半角形态本身是数字写法的一部分，换成全角就错了（3.14、20:22）。
///
/// 其余标点不进这张表：`\` 换成的是顿号，`?` `!` `;`、括号、引号也没有可信的
/// 半角写法，数字后面照常换成中文标点（#250）。圆括号数字后面也是中文的：中文里
/// 「1）」「（2）」编号比算式常见得多。
///
/// 用户退格删掉这里的标点、紧接着再按同一个键时，会话不按数字算、照常换中文标点
/// （`1,` 退格 `,` → `1，`，#336）：那是明确不要半角，这张表本身不用改。
const NUMERIC_PUNCT: &str = ".,:%$~^_<>[]";

/// 数字后面打这个符号时保持半角（数字写法的一部分，见 [`NUMERIC_PUNCT`]）。
pub fn numeric_punct(ascii: char) -> bool {
    NUMERIC_PUNCT.contains(ascii)
}

/// 数字之间可自动转为英文半角的中文全角标点（对标微信「符号自动转换」：例如 `12：00` → `12:00`）。
/// 不包含与「符号自动补全」重叠的 `《`/`》`，避免两者同开时出现孤立右书名号。
pub fn between_digits_punct_ascii(fullwidth: char) -> Option<char> {
    match fullwidth {
        '。' => Some('.'),
        '：' => Some(':'),
        '，' => Some(','),
        '～' => Some('~'),
        _ => None,
    }
}

/// ASCII 标点是否属于「数字间自动转为英文半角」的集合。
pub fn is_between_digits_punct(ascii: char) -> bool {
    matches!(ascii, '.' | ':' | ',' | '~')
}

/// 同 [`punct_with`]，但不对数字后的标点提前保持半角（始终先按样式输出中文全角标点；
/// 若开启「符号自动转换」，由会话在紧接着输入下一个数字时回退替换为英文标点）。
pub fn punct_no_numeric(
    ascii: char,
    style: PunctStyle,
    prev: Option<char>,
    quotes: &mut [bool; 2],
) -> Option<&'static str> {
    if style == PunctStyle::Halfwidth {
        return None;
    }
    if ascii == '"' || ascii == '\'' {
        return Some(quote(ascii, prev, quotes));
    }
    fullwidth_punct(ascii)
}

/// 同 [`punct`]，引号左右交替的状态由调用方保管（每个输入会话一份：在 A 应用里开的引号，
/// 到 B 应用里不该变成右引号）。`quotes` 是双引号、单引号各自上一次给的是不是左引号。
pub fn punct_with(
    ascii: char,
    style: PunctStyle,
    prev: Option<char>,
    quotes: &mut [bool; 2],
) -> Option<&'static str> {
    if style == PunctStyle::Halfwidth {
        return None;
    }
    if prev.is_some_and(|c| c.is_ascii_digit()) && NUMERIC_PUNCT.contains(ascii) {
        return None;
    }
    if ascii == '"' || ascii == '\'' {
        return Some(quote(ascii, prev, quotes));
    }
    fullwidth_punct(ascii)
}

thread_local! {
    /// 双引号、单引号各自上一次给的是不是左引号。
    static QUOTE_OPEN: std::cell::Cell<[bool; 2]> = const { std::cell::Cell::new([false; 2]) };
}

/// 引号左右交替：“……” ‘……’。光标前是空白或左括号时一定给左引号。
fn quote(ascii: char, prev: Option<char>, quotes: &mut [bool; 2]) -> &'static str {
    let (slot, open, close) = if ascii == '"' {
        (0, "“", "”")
    } else {
        (1, "‘", "’")
    };
    let want_open =
        prev.is_some_and(|c| c.is_whitespace() || "(（[【<《{「『".contains(c)) || !quotes[slot];
    quotes[slot] = want_open;
    if want_open {
        open
    } else {
        close
    }
}

/// 按拼音或中文名前缀检索符号。
pub fn search(query: &str, limit: usize) -> Vec<&'static Symbol> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<&'static Symbol> = SYMBOLS
        .iter()
        .filter(|sym| sym.names.iter().any(|name| name.starts_with(&q)))
        .collect();
    // 名字完全相等的排前面
    out.sort_by_key(|sym| {
        if sym.names.iter().any(|name| *name == q) {
            0
        } else {
            1
        }
    });
    out.truncate(limit.max(1));
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_punctuation() {
        assert_eq!(fullwidth_punct(','), Some("，"));
        assert_eq!(fullwidth_punct('?'), Some("？"));
        assert_eq!(fullwidth_punct('a'), None);
    }

    #[test]
    fn at_hash_percent_stay_ascii_and_braces_are_corner_brackets() {
        use PunctStyle::*;
        for c in ['@', '#', '%', '&', '*', '/', '+', '='] {
            assert_eq!(punct(c, Fullwidth, None), None, "{c}");
        }
        assert_eq!(punct('{', Fullwidth, None), Some("「"));
        assert_eq!(punct('}', Fullwidth, Some('好')), Some("」"));
        assert_eq!(punct('[', Fullwidth, None), Some("【"));
        assert_eq!(punct('{', Halfwidth, None), None);
    }

    #[test]
    fn punct_follows_style() {
        use PunctStyle::*;
        for c in [',', '.', '(', ')', ';', ':', '?', '!'] {
            assert_eq!(punct(c, Halfwidth, None), None, "{c}");
            assert_eq!(punct(c, Fullwidth, None), fullwidth_punct(c), "{c}");
        }
        assert_eq!(punct(',', Fullwidth, Some('好')), Some("，"));
    }

    #[test]
    fn punct_after_digit_stays_ascii() {
        use PunctStyle::*;
        // 3.14、20:22、3,000、50%、3~5、5$、3^2、3<5、a[3]：数字写法里的符号都原样
        for c in ['.', ':', ',', '%', '$', '~', '^', '_', '<', '>', '[', ']'] {
            assert_eq!(punct(c, Fullwidth, Some('3')), None, "{c}");
        }
        assert_eq!(punct('.', Fullwidth, Some('好')), Some("。"));
        assert_eq!(punct('.', Fullwidth, Some('a')), Some("。"));
        assert_eq!(punct(':', Fullwidth, Some('好')), Some("："));
        // 全角数字不算
        assert_eq!(punct(':', Fullwidth, Some('３')), Some("："));

        // 顿号没有半角形态，数字后面照常是「、」；问号、括号、直角引号也一样（#250）
        assert_eq!(punct('\\', Fullwidth, Some('1')), Some("、"));
        assert_eq!(punct('\\', Fullwidth, Some('好')), Some("、"));
        assert_eq!(punct('?', Fullwidth, Some('3')), Some("？"));
        assert_eq!(punct('!', Fullwidth, Some('3')), Some("！"));
        assert_eq!(punct(';', Fullwidth, Some('3')), Some("；"));
        assert_eq!(punct(')', Fullwidth, Some('3')), Some("）"));
        assert_eq!(punct('}', Fullwidth, Some('3')), Some("」"));
        assert!(punct('"', Fullwidth, Some('3')).is_some());
        assert!(punct('\'', Fullwidth, Some('3')).is_some());
        // 半角样式还是原样
        assert_eq!(punct('\\', Halfwidth, Some('1')), None);
    }

    /// 主流输入法的写法：Shift+6 省略号、Shift+- 破折号、Shift+4 人民币符号、` 间隔号。
    /// 反馈见 https://x.com/so1v3/status/2120415675969896729
    #[test]
    fn maps_ellipsis_dash_yuan_and_middle_dot() {
        use PunctStyle::*;
        assert_eq!(punct('^', Fullwidth, None), Some("……"));
        assert_eq!(punct('_', Fullwidth, None), Some("——"));
        assert_eq!(punct('$', Fullwidth, None), Some("￥"));
        assert_eq!(punct('`', Fullwidth, None), Some("·"));
        assert_eq!(punct('^', Halfwidth, None), None);
    }

    #[test]
    fn quotes_alternate_left_and_right() {
        use PunctStyle::*;
        // 各测试跑在自己的线程里，引号状态是线程内的
        assert_eq!(punct('"', Fullwidth, None), Some("“"));
        assert_eq!(punct('"', Fullwidth, Some('好')), Some("”"));
        assert_eq!(punct('"', Fullwidth, Some('。')), Some("“"));
        // 单引号单独记
        assert_eq!(punct('\'', Fullwidth, None), Some("‘"));
        assert_eq!(punct('"', Fullwidth, Some('好')), Some("”"));
        assert_eq!(punct('\'', Fullwidth, None), Some("’"));
        // 光标前是空白或左括号：一定是左引号
        assert_eq!(punct('"', Fullwidth, None), Some("“"));
        assert_eq!(punct('"', Fullwidth, Some(' ')), Some("“"));
        assert_eq!(punct('"', Fullwidth, Some('（')), Some("“"));
        assert_eq!(punct('"', Halfwidth, None), None);
    }

    #[test]
    fn numbered_symbols_cover_each_group() {
        // 圈号到 50、实心圈到 20、括号/带点到 20、罗马数字到 12
        assert_eq!(search("quan50", 1)[0].text, "㊿");
        assert_eq!(search("quanxin20", 1)[0].text, "⓴");
        assert_eq!(search("kuohao20", 1)[0].text, "⒇");
        assert_eq!(search("daidian20", 1)[0].text, "⒛");
        assert_eq!(search("luoma12", 1)[0].text, "Ⅻ");
        assert_eq!(search("luomaxiao12", 1)[0].text, "ⅻ");
        // 打编号、「几号」的拼音、中文名都行（#347）
        assert_eq!(search("liuhao", 1)[0].text, "⑥");
        assert!(search("liu", 20).iter().any(|sym| sym.text == "⑥"));
        assert_eq!(search("六号", 1)[0].text, "⑥");
        assert_eq!(search("圆圈6", 1)[0].text, "⑥");
        // 面板搜索只有字母，文档里的例子按面板能打出来的查
        assert_eq!(search("quan", 1)[0].text, "⓪");
        assert_eq!(search("luoma", 1)[0].text, "Ⅰ");
    }

    #[test]
    fn numbered_symbols_do_not_claim_bare_pinyin_or_digits() {
        // 表情面板里名字完全对上的符号排在 emoji 前面：编号符号要是收了 san、shi、6 这种名字，
        // 搜这些拼音时一整页都是 ③❸⑶⒊Ⅲ，emoji 被挤出去
        for q in ["yi", "er", "san", "si", "wu", "liu", "qi", "ba", "jiu", "shi", "ershi", "6", "12"] {
            let exact: Vec<&str> =
                SYMBOLS.iter().filter(|sym| sym.names.contains(&q)).map(|sym| sym.text).collect();
            assert!(exact.is_empty(), "{q}: {exact:?}");
        }
    }

    #[test]
    fn symbol_texts_are_unique() {
        let mut texts: Vec<&str> = SYMBOLS.iter().map(|sym| sym.text).collect();
        texts.sort_unstable();
        texts.dedup();
        assert_eq!(texts.len(), SYMBOLS.len());
    }

    #[test]
    fn searches_by_pinyin_prefix() {
        let hits = search("juhao", 5);
        assert_eq!(hits[0].text, "。");
        let hits = search("kuo", 5);
        assert!(hits.iter().any(|s| s.text == "（"));
        assert!(hits.iter().any(|s| s.text == "）"));
    }

    #[test]
    fn searches_by_chinese_name() {
        let hits = search("逗号", 3);
        assert_eq!(hits[0].text, "，");
    }

    #[test]
    fn exact_name_ranks_first() {
        let hits = search("yinhao", 5);
        assert!(hits.len() >= 2);
        assert!(hits[0].names.contains(&"yinhao"));
    }

    #[test]
    fn empty_query_returns_nothing() {
        assert!(search("", 5).is_empty());
        assert!(search("   ", 5).is_empty());
    }
}
