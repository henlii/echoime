/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.rime

/**
 * 严格门控的 QWERTY 物理邻键与字母错序拼音纠错器（与桌面端 Rust 实现保持一致）：
 * - 只要原始输入能完整切分为标准普通话拼音音节（如 `jiucuo`），直接返回空列表（零误伤）；
 * - 仅在无法切分为合法拼音时，按「相邻字母错序 → 重复误触去重 → QWERTY 邻键替换」搜索合法修复。
 */
object EchoPinyinCorrector {

    private val standardSyllables: Set<String> = setOf(
        "a", "ai", "an", "ang", "ao",
        "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
        "ca", "cai", "can", "cang", "cao", "ce", "cei", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
        "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
        "e", "ei", "en", "eng", "er",
        "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
        "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
        "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
        "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
        "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
        "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
        "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
        "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
        "o", "ou",
        "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
        "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
        "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
        "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
        "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
        "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
        "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
        "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
        "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo"
    )

    private fun qwertyNeighbors(c: Char): String = when (c) {
        'q' -> "wa"
        'w' -> "qesa"
        'e' -> "wrds"
        'r' -> "etfd"
        't' -> "rygf"
        'y' -> "tuhg"
        'u' -> "yijh"
        'i' -> "uokj"
        'o' -> "iplk"
        'p' -> "ol"
        'a' -> "qwsz"
        's' -> "awedxz"
        'd' -> "serfcx"
        'f' -> "drtgvc"
        'g' -> "ftyhbv"
        'h' -> "gyujnb"
        'j' -> "huikmn"
        'k' -> "jiolm"
        'l' -> "kop"
        'z' -> "asx"
        'x' -> "zsdc"
        'c' -> "xdfv"
        'v' -> "cfgb"
        'b' -> "vghn"
        'n' -> "bhjm"
        'm' -> "njk"
        else -> ""
    }

    fun minValidSyllableCount(raw: String): Int? {
        val n = raw.length
        if (n == 0 || !raw.all { it in 'a'..'z' }) return null
        val dp = IntArray(n + 1) { Int.MAX_VALUE }
        dp[0] = 0
        for (i in 0 until n) {
            if (dp[i] == Int.MAX_VALUE) continue
            val maxLen = minOf(6, n - i)
            for (len in 1..maxLen) {
                if (raw.substring(i, i + len) in standardSyllables) {
                    dp[i + len] = minOf(dp[i + len], dp[i] + 1)
                }
            }
        }
        return if (dp[n] == Int.MAX_VALUE) null else dp[n]
    }

    fun canSegmentValidPinyin(raw: String): Boolean = minValidSyllableCount(raw) != null

    fun repairBrokenPinyin(raw: String): List<String> {
        if (raw.length !in 3..24 || !raw.all { it in 'a'..'z' }) return emptyList()
        if (canSegmentValidPinyin(raw)) return emptyList()

        val best = HashMap<String, Pair<Int, Int>>()
        fun record(cand: String, cost: Int) {
            val syls = minValidSyllableCount(cand) ?: return
            val score = cost to syls
            val prev = best[cand]
            if (prev == null || score.first < prev.first || (score.first == prev.first && score.second < prev.second)) {
                best[cand] = score
            }
        }

        val chars = raw.toCharArray()
        val n = chars.size

        // 1. 相邻字母错序
        for (i in 0 until n - 1) {
            if (chars[i] != chars[i + 1]) {
                val buf = chars.copyOf()
                val tmp = buf[i]
                buf[i] = buf[i + 1]
                buf[i + 1] = tmp
                record(String(buf), 1)
            }
        }

        // 2. 重复误触去重
        for (i in 0 until n - 1) {
            if (chars[i] == chars[i + 1]) {
                val sb = StringBuilder(n - 1)
                sb.append(chars, 0, i)
                sb.append(chars, i + 1, n - i - 1)
                record(sb.toString(), 1)
            }
        }

        // 3. QWERTY 邻键单字替换
        for (i in 0 until n) {
            for (nb in qwertyNeighbors(chars[i])) {
                val buf = chars.copyOf()
                buf[i] = nb
                record(String(buf), 2)
            }
        }

        return best.entries
            .sortedWith(compareBy<Map.Entry<String, Pair<Int, Int>>>({ it.value.first }, { it.value.second }, { it.key.length }, { it.key }))
            .take(2)
            .map { it.key }
    }
}
