#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
"""
构建 EchoIME 独立高频简拼优先表（`desktop/third_party/wowtype-core/data/jianpin_priority.tsv`），
并可选执行 `--calibrate` 将口语词库频次校准至 `rime-ice` p98.5~p99.2 区间（85,000~145,000）。

原则：
- 2 字母简拼高度歧义，仅白名单保留极少数无争议刚需（如 `wx`/`nh`/`sm`/`xx`/`dm`），避免压过「怎么/一下/以后/因为」等超高频双字词；
- 自动剔除所有合法单音节/多音节全拼键、双字母声母 `zh`/`ch`/`sh` 及常见英文/科技缩写撞键；
- 强加成（+1.6~+3.2）聚焦在低歧义的 3~4 字母日常口语与数字生活简拼。
"""

import argparse
import re
from pathlib import Path
from typing import Dict, List, Set, Tuple

CJK_RE = re.compile(r"^[\u4e00-\u9fff]{2,4}$")

# 合法标准拼音音节集合（用于自动过滤 2~4 字母可拆为合法全拼的死键与声母键）
VALID_SYLLABLES: Set[str] = {
    "a", "ai", "an", "ang", "ao", "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er", "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hm", "hng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "m", "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "n", "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou", "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
}

# 禁止进入简拼优先表的键（双字母声母 + 常见英文/科技短缩写）
BLOCKED_KEYS: Set[str] = {
    "zh", "ch", "sh",
    "ssh", "ssl", "cd", "cp", "pc", "by", "my", "bay", "elm", "wc", "xxl",
    "api", "app", "cpu", "gpu", "ram", "rom", "ssd", "usb", "url", "dns", "vpn", "sql", "xml", "css", "pdf", "ppt", "zip",
}

# 2 字母简拼极简白名单（仅保留极少数无争议高频键且控制温和加成）
ALLOWED_TWO_LETTER: Dict[str, Tuple[str, str, float]] = {
    "wx": ("wei xin", "微信", 1.8),
    "nh": ("ni hao", "你好", 1.0),
    "sm": ("shen me", "什么", 1.0),
    "xx": ("xie xie", "谢谢", 0.8),
    "dm": ("dai ma", "代码", 0.8),
}

# 3~4 字母现代高频口语/科技/生活简拼核心表：(拼音, 词, 相对加成)
CURATED_JIANPIN_3_4: List[Tuple[str, str, float]] = [
    ("shu ru fa", "输入法", 2.8),
    ("zen me ban", "怎么办", 2.6),
    ("mei wen ti", "没问题", 2.6),
    ("bu hao yi si", "不好意思", 2.8),
    ("mei guan xi", "没关系", 2.6),
    ("jin tian wan shang", "今天晚上", 2.6),
    ("ming tian shang wu", "明天上午", 2.6),
    ("ming tian xia wu", "明天下午", 2.4),
    ("jin tian xia wu", "今天下午", 2.4),
    ("bu zhi dao", "不知道", 2.8),
    ("ke yi de", "可以的", 2.6),
    ("xin ku le", "辛苦了", 2.6),
    ("xian zhe yang", "先这样", 3.0),
    ("jiu zhe yang", "就这样", 2.6),
    ("shou ji hao", "手机号", 2.6),
    ("shen fen zheng", "身份证", 2.8),
    ("yin hang ka", "银行卡", 2.8),
    ("da shu ju", "大数据", 3.2),
    ("ren gong zhi neng", "人工智能", 2.8),
    ("fu wu qi", "服务器", 2.8),
    ("shu ju ku", "数据库", 2.8),
    ("jian tie ban", "剪贴板", 3.2),
    ("wei shen me", "为什么", 2.8),
    ("zen me yang", "怎么样", 2.8),
    ("bu ke qi", "不客气", 2.6),
    ("xia ban hou", "下班后", 2.8),
    ("gang kan dao", "刚看到", 2.8),
    ("da gai de", "大概的", 2.6),
    ("da gong de", "打工的", 2.4),
    ("da mo xing", "大模型", 3.0),
    ("xiao cheng xu", "小程序", 2.8),
    ("peng you quan", "朋友圈", 2.8),
    ("zhi fu bao", "支付宝", 2.8),
    ("er wei ma", "二维码", 2.8),
    ("yan zheng ma", "验证码", 2.8),
    ("kuai di gui", "快递柜", 2.8),
    ("zi ti gui", "自提柜", 2.8),
    ("xie xie ni", "谢谢你", 2.6),
    ("ma fan ni", "麻烦你", 2.6),
    ("hao de ne", "好的呢", 2.6),
    ("shou dao le", "收到了", 2.6),
    ("yi shou dao", "已收到", 2.6),
    ("kan yi xia", "看一下", 2.6),
    ("wen yi xia", "问一下", 2.6),
    ("deng yi xia", "等一下", 2.6),
    ("shuo yi xia", "说一下", 2.4),
    ("fa gei ni", "发给你", 2.8),
    ("gei ni fa", "给你发", 2.6),
    ("bang wo kan", "帮我看", 2.6),
    ("you shi jian", "有时间", 2.6),
    ("mei shi jian", "没时间", 2.6),
    ("bu yong le", "不用了", 2.6),
    ("bu yong xie", "不用谢", 2.6),
    ("mei shi er", "没事儿", 2.4),
    ("hai hao ba", "还好吧", 2.4),
    ("ting hao de", "挺好的", 2.6),
    ("man bu cuo", "蛮不错", 2.4),
    ("zhen bu cuo", "真不错", 2.6),
    ("hao bu hao", "好不好", 2.6),
    ("xing bu xing", "行不行", 2.6),
    ("mang bu mang", "忙不忙", 2.6),
    ("yao bu yao", "要不要", 2.6),
    ("you mei you", "有没有", 2.8),
    ("shi bu shi", "是不是", 2.8),
    ("neng bu neng", "能不能", 2.8),
    ("dui bu dui", "对不对", 2.6),
    ("ke bu ke yi", "可不可以", 2.8),
    ("ying gai ke yi", "应该可以", 2.6),
    ("wo jue de", "我觉得", 2.8),
    ("wo zhi dao", "我知道", 2.8),
    ("wo ming bai", "我明白", 2.6),
    ("wo kan kan", "我看看", 2.6),
    ("ni kan kan", "你看看", 2.6),
    ("zen me shuo", "怎么说", 2.6),
    ("zen me hui shi", "怎么回事", 2.8),
    ("sha qing kuang", "啥情况", 2.6),
    ("shen me qing kuang", "什么情况", 2.8),
    ("da dian hua", "打电话", 2.8),
    ("fa xiao xi", "发消息", 2.6),
    ("fa wei xin", "发微信", 2.8),
    ("fa you jian", "发邮件", 2.6),
    ("chuan wen jian", "传文件", 2.6),
    ("dian wai mai", "点外卖", 2.8),
    ("na kuai di", "拿快递", 2.8),
    ("qu kuai di", "取快递", 2.8),
    ("zuo di tie", "坐地铁", 2.6),
    ("da che qu", "打车去", 2.4),
    ("kan dian ying", "看电影", 2.6),
    ("chi huo guo", "吃火锅", 2.8),
    ("he nai cha", "喝奶茶", 2.8),
    ("he ka fei", "喝咖啡", 2.8),
    ("wan you xi", "玩游戏", 2.6),
    ("shua shi pin", "刷视频", 2.6),
    ("kai shi pin", "开视频", 2.4),
    ("yu yin shu ru", "语音输入", 2.8),
    ("zi dong geng xin", "自动更新", 2.6),
    ("dian nao ban", "电脑版", 2.6),
    ("shou ji ban", "手机版", 2.6),
    ("an zhuo ban", "安卓版", 2.6),
    ("ping guo shou ji", "苹果手机", 2.6),
    ("zhuo mian ban", "桌面版", 2.6),
    ("chong qi dian nao", "重启电脑", 2.6),
    ("yun tong bu", "云同步", 2.6),
    ("ci ku geng xin", "词库更新", 2.6),
    ("hou xuan ci", "候选词", 2.8),
    ("jiu gong ge", "九宫格", 2.8),
    ("quan jian pan", "全键盘", 2.6),
    ("kuai jie jian", "快捷键", 2.8),
    ("you jian cai dan", "右键菜单", 2.8),
    ("xuan fu tiao", "悬浮条", 2.6),
    ("tou ming du", "透明度", 2.4),
    ("ming an zhu ti", "明暗主题", 2.4),
    ("shen se mo shi", "深色模式", 2.6),
    ("qian se mo shi", "浅色模式", 2.6),
    ("zi dong tian chong", "自动填充", 2.8),
    ("mi ma guan li", "密码管理", 2.6),
    ("wen jian chuan shu", "文件传输", 2.8),
    ("ju yu wang", "局域网", 2.8),
    ("nei wang chuan tou", "内网穿透", 2.8),
    ("fan xiang dai li", "反向代理", 2.6),
    ("huan jing bian liang", "环境变量", 2.8),
    ("ming ling hang", "命令行", 2.8),
    ("liu lan qi", "浏览器", 2.8),
    ("bian ji qi", "编辑器", 2.6),
    ("bian yi qi", "编译器", 2.6),
    ("kai fa zhe", "开发者", 2.6),
    ("cheng xu yuan", "程序员", 2.8),
    ("ce shi yong li", "测试用例", 2.8),
    ("dan yuan ce shi", "单元测试", 2.8),
    ("dai ma shen cha", "代码审查", 2.6),
    ("ban ben kong zhi", "版本控制", 2.6),
    ("fen zhi he bing", "分支合并", 2.6),
    ("zhuang tai lan", "状态栏", 2.6),
    ("gong ju lan", "工具栏", 2.6),
    ("dao hang lan", "导航栏", 2.6),
    ("tong zhi lan", "通知栏", 2.6),
    ("sou suo kuang", "搜索框", 2.6),
    ("shu ru kuang", "输入框", 2.8),
    ("dui hua kuang", "对话框", 2.6),
    ("bei wang lu", "备忘录", 2.8),
    ("ji shi ben", "记事本", 2.6),
    ("ji suan qi", "计算器", 2.6),
    ("tian qi yu bao", "天气预报", 2.8),
    ("hong lv deng", "红绿灯", 2.6),
    ("ting che chang", "停车场", 2.8),
    ("chong dian zhuang", "充电桩", 2.8),
    ("xin neng yuan", "新能源", 2.6),
    ("gao tie zhan", "高铁站", 2.8),
    ("huo che piao", "火车票", 2.8),
    ("gou wu che", "购物车", 2.8),
    ("you hui quan", "优惠券", 2.8),
    ("nian zhong jiang", "年终奖", 2.8),
    ("gong ji jin", "公积金", 2.8),
    ("ge ren suo de", "个人所得", 2.4),
    ("du zi teng", "肚子疼", 2.6),
    ("jian shen fang", "健身房", 2.8),
]


def is_plain_pinyin(s: str) -> bool:
    n = len(s)
    dp = [False] * (n + 1)
    dp[0] = True
    for i in range(n):
        if not dp[i]:
            continue
        for j in range(i + 1, min(n, i + 6) + 1):
            if s[i:j] in VALID_SYLLABLES:
                dp[j] = True
    return dp[n]


def initials_of(pinyin: str) -> str:
    parts = [p.strip().lower() for p in pinyin.split() if p.strip()]
    return "".join(p[0] for p in parts if p and "a" <= p[0] <= "z")


def read_colloquial_tsv(src_path: Path) -> List[Tuple[str, str, int]]:
    parsed: List[Tuple[str, str, int]] = []
    for raw in src_path.read_text(encoding="utf-8").splitlines():
        s = raw.strip()
        if not s or s.startswith("#"):
            continue
        cols = raw.split("\t")
        if len(cols) < 2:
            continue
        py = cols[0].strip()
        word = cols[1].strip()
        freq = int(float(cols[2])) if len(cols) >= 3 and cols[2].strip() else 90000
        parsed.append((py, word, freq))
    return parsed


def calibrate_colloquial_tsv(src_path: Path, mirror_path: Path) -> List[Tuple[str, str, int]]:
    """将口语词库频次校准到 rime-ice p98.5~p99.2 区间（85,000~145,000）。"""
    out_lines: List[str] = []
    parsed: List[Tuple[str, str, int]] = []
    for raw in src_path.read_text(encoding="utf-8").splitlines():
        s = raw.strip()
        if not s or s.startswith("#"):
            out_lines.append(raw)
            continue
        cols = raw.split("\t")
        if len(cols) < 2:
            out_lines.append(raw)
            continue
        py = cols[0].strip()
        word = cols[1].strip()
        old_freq = int(float(cols[2])) if len(cols) >= 3 and cols[2].strip() else 30000
        if old_freq < 70000:
            ratio = max(0.0, min(1.0, (old_freq - 24000) / 10000.0))
            new_freq = int(round(85000 + ratio * 60000))
        else:
            new_freq = min(160000, old_freq)
        out_lines.append(f"{py}\t{word}\t{new_freq}")
        parsed.append((py, word, new_freq))
    rendered = "\n".join(out_lines) + "\n"
    src_path.write_text(rendered, encoding="utf-8")
    if mirror_path.parent.is_dir():
        mirror_path.write_text(rendered, encoding="utf-8")
    return parsed


def main():
    parser = argparse.ArgumentParser(description="生成独立高频简拼优先表（可选校准口语词频）")
    parser.add_argument("--colloquial", type=Path, default=Path("scripts/daily-colloquial.tsv"))
    parser.add_argument(
        "--seed-mirror",
        type=Path,
        default=Path("desktop/runtime/wowtype-data/seed-packs/daily_chat.tsv"),
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("desktop/third_party/wowtype-core/data/jianpin_priority.tsv"),
    )
    parser.add_argument(
        "--calibrate",
        action="store_true",
        help="显式原地校准 daily-colloquial.tsv 与 seed-packs/daily_chat.tsv 频次",
    )
    args = parser.parse_args()

    if args.calibrate:
        colloquial_entries = calibrate_colloquial_tsv(args.colloquial, args.seed_mirror)
    else:
        colloquial_entries = read_colloquial_tsv(args.colloquial)

    table: Dict[str, Dict[str, Tuple[str, float]]] = {}

    def add(py: str, word: str, boost: float):
        if not CJK_RE.match(word):
            return
        syls = [p.strip().lower() for p in py.split() if p.strip()]
        if len(syls) != len(word):
            return
        jp = initials_of(" ".join(syls))
        if not (2 <= len(jp) <= 4):
            return
        if jp in BLOCKED_KEYS or is_plain_pinyin(jp):
            return
        bucket = table.setdefault(jp, {})
        prev = bucket.get(word)
        if prev is None or boost > prev[1]:
            bucket[word] = (" ".join(syls), boost)

    # 1. 极简 2 字母白名单
    for _, (py, word, boost) in ALLOWED_TWO_LETTER.items():
        add(py, word, boost)

    # 2. 3~4 字母核心现代口语/科技/生活简拼表
    for py, word, boost in CURATED_JIANPIN_3_4:
        add(py, word, boost)

    # 3. 口语常用语表（仅纳入 3~4 字低歧义简拼，2 字不覆盖通用词频）
    for py, word, freq in colloquial_entries:
        n = len(word)
        if n == 3:
            boost = 2.0 if freq >= 120000 else 1.7
        elif n == 4:
            boost = 2.2 if freq >= 120000 else 1.9
        else:
            continue
        add(py, word, boost)

    lines = [
        "# EchoIME 独立高频简拼优先表（由 scripts/build-jianpin-priority.py 生成）",
        "# 格式: 简拼键<TAB>词<TAB>全拼<TAB>权重加成",
        "# SPDX-License-Identifier: GPL-3.0-or-later",
    ]
    total_rows = 0
    for jp in sorted(table.keys()):
        items = sorted(table[jp].items(), key=lambda kv: (-kv[1][1], kv[0]))[:4]
        for word, (py, boost) in items:
            lines.append(f"{jp}\t{word}\t{py}\t{boost:.2f}")
            total_rows += 1

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(
        f"已生成简拼优先表 {total_rows} 条 ({len(table)} 个无冲突简拼键，calibrate={args.calibrate}) -> {args.output}"
    )


if __name__ == "__main__":
    main()
