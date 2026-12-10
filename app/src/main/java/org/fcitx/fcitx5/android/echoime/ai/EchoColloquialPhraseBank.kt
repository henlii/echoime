/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

/**
 * 第三层 A：内置轻量日常口语短句衔接库（纯本地，零延迟）。
 * 解决冷启动与离线场景下标点后接续和日常口语短句补全问题。
 */
object EchoColloquialPhraseBank {

    // 逗号/顿号/分号后的自然口语衔接（按前句末尾关键词匹配）
    private val COMMA_RULES: List<Pair<List<String>, List<String>>> = listOf(
        listOf("不好意思", "抱歉", "对不起") to listOf("刚看到消息", "让你久等了", "我晚点回复你", "麻烦你了"),
        listOf("好的", "好嘞", "可以", "没问题") to listOf("我马上看看", "收到", "那就这么定了"),
        listOf("谢谢", "感谢", "多谢") to listOf("麻烦你了", "辛苦了", "太感谢了", "回头请你吃饭"),
        listOf("没事", "没关系", "不客气") to listOf("不用客气", "慢慢来", "不着急", "有需要随时说"),
        listOf("下雨", "下雨了", "下雪", "降温", "天气冷") to listOf("记得带伞", "出门注意安全", "注意保暖", "懒得出门了"),
        listOf("天气好", "天气不错", "天气真好") to listOf("出去逛逛吧", "适合出门", "心情都变好了"),
        listOf("在吗", "忙吗", "方便吗") to listOf("有个事想问你", "方便聊一下吗", "有空回我一下"),
        listOf("到了", "到家了", "回来了") to listOf("跟你说一声", "早点休息", "放心吧", "刚进门"),
        listOf("辛苦", "辛苦了") to listOf("早点休息", "注意身体", "麻烦你了"),
        listOf("麻烦", "麻烦你") to listOf("帮我看一下", "抽空确认一下", "发我一下"),
        listOf("等等", "稍等", "等一下", "等会儿") to listOf("我马上过来", "我看一下", "马上就好", "稍后发你"),
        listOf("其实", "不过", "但是", "就是") to listOf("我觉得可以", "问题不大", "还是要确认一下", "我再看看"),
        listOf("顺便", "对了") to listOf("问一下", "帮我看看", "还有个事", "记得带一下"),
        listOf("如果", "要是", "假如") to listOf("有需要随时说", "方便的话", "没问题的话", "可以的话"),
        listOf("已经", "刚刚", "刚才") to listOf("发给你了", "处理好了", "看到了", "在路上了"),
        listOf("这边", "我们", "咱们") to listOf("已经确认好了", "先按这个来", "晚点同步你", "一会碰一下"),
        listOf("今天", "明天", "后天", "周末") to listOf("有空吗", "什么安排", "一起吃个饭", "我有点事"),
        listOf("晚上", "中午", "下午", "早上") to listOf("一起吃个饭", "有空吗", "再联系", "我发给你"),
        listOf("开会", "在开会", "加班", "在忙") to listOf("一会回你", "晚点联系", "结束跟你说", "稍等一下"),
        listOf("下班", "下班了") to listOf("准备回家", "一会去吃饭", "今天好累"),
        listOf("收到", "明白了", "知道了", "了解") to listOf("我马上处理", "没问题", "好的谢谢", "回头同步你"),
        listOf("太好了", "真不错", "太棒了") to listOf("那我们就定了", "期待一下", "辛苦了"),
        listOf("快到了", "马上到", "在路上") to listOf("大概十分钟", "一会见", "马上就好"),
        listOf("看了一下", "看了下", "查了一下") to listOf("应该没问题", "有点小问题", "还需要确认一下"),
        listOf("发你了", "发给你了") to listOf("你看下对不对", "查收一下", "有问题告诉我"),
        listOf("忘带了", "忘记了", "忘了") to listOf("一会补发你", "下次注意", "真不好意思"),
        listOf("太晚了", "不早了") to listOf("早点休息吧", "明天再说", "晚安"),
        listOf("有空", "有时间") to listOf("一起吃个饭", "出来坐坐", "聊一下"),
        listOf("没空", "没时间", "走不开") to listOf("下次再约", "改天吧", "真不好意思"),
        listOf("别急", "别担心", "放心") to listOf("问题不大", "会处理好的", "慢慢来"),
        listOf("先这样", "就这样") to listOf("有事随时联系", "回头见", "辛苦了"),
        listOf("挺好的", "还不错") to listOf("我也觉得", "可以试试", "那就这个吧"),
        listOf("说实话", "老实说") to listOf("我觉得还行", "有点麻烦", "不太确定"),
        listOf("按理说", "正常来说") to listOf("应该没问题", "今天能搞定", "不会太久"),
        listOf("没想到", "真没想到") to listOf("这么快就好了", "会是这样", "还挺顺利的"),
        listOf("好久不见", "好久没联系") to listOf("最近怎么样", "有空聚一下", "一切都好吧"),
        listOf("早安", "早上好") to listOf("今天加油", "新的一天", "出门注意安全"),
        listOf("晚安") to listOf("早点休息", "好梦", "明天见")
    )

    // 句末标点（？/。/！）后的自然下一句
    private val QUESTION_RULES: List<Pair<List<String>, List<String>>> = listOf(
        listOf("有空吗", "有时间吗", "方便吗") to listOf("一起吃个饭", "方便的话告诉我", "出去逛逛"),
        listOf("在吗", "忙吗") to listOf("有个事想问你", "方便聊一下吗", "有空回我一下"),
        listOf("怎么样", "如何", "行不行") to listOf("麻烦确认一下", "你看合适吗", "方便给个反馈"),
        listOf("到哪了", "在哪", "到了吗") to listOf("我已经在门口了", "慢点不着急", "到了跟我说一声"),
        listOf("吃什么", "吃了吗") to listOf("一起吃个饭吧", "随便吃点", "你想吃什么")
    )

    private val STATEMENT_END_RULES: List<Pair<List<String>, List<String>>> = listOf(
        listOf("你好", "您好", "哈喽") to listOf("请问有什么可以帮您", "方便聊一下吗", "有个事想咨询"),
        listOf("早上好", "早安") to listOf("今天天气不错", "出门注意安全", "祝今天顺利"),
        listOf("晚安") to listOf("早点休息", "明天见", "做个好梦"),
        listOf("收到", "好的", "知道了") to listOf("我马上处理", "回头同步你", "谢谢"),
        listOf("谢谢", "感谢") to listOf("辛苦了", "麻烦你了", "不客气"),
        listOf("辛苦了") to listOf("早点休息", "注意身体", "明天见")
    )

    // 句中未打标点时的常见短句续写
    private val MID_CLAUSE_RULES: List<Pair<List<String>, List<String>>> = listOf(
        listOf("不好意思") to listOf("，刚看到", "，让你久等了", "，麻烦你了"),
        listOf("麻烦") to listOf("帮我看一下", "发我一下", "你了", "抽空确认一下"),
        listOf("请问") to listOf("一下", "方便吗", "这个怎么弄", "什么时候方便"),
        listOf("我觉得") to listOf("可以", "没问题", "挺好的", "还得再看看"),
        listOf("一会") to listOf("过去", "发给你", "再联系", "见"),
        listOf("今天") to listOf("天气真不错", "有点忙", "晚上有空吗", "下午再说"),
        listOf("明天") to listOf("有空吗", "上午再说", "见", "发给你"),
        listOf("周末") to listOf("有空吗", "一起吃个饭", "什么安排"),
        listOf("好的") to listOf("没问题", "，收到", "，我马上看"),
        listOf("等一下") to listOf("，我马上过来", "，我看一下", "就好"),
        listOf("没关系") to listOf("，不着急", "，慢慢来", "的"),
        listOf("刚刚") to listOf("发给你了", "看到消息", "忙完", "到家"),
        listOf("已经") to listOf("发给你了", "处理好了", "到了", "确认好了"),
        listOf("应该") to listOf("没问题", "可以", "快好了", "差不多了"),
        listOf("可能") to listOf("要晚一点", "有点忙", "不太方便", "来不及"),
        listOf("大概") to listOf("十分钟", "半小时", "明天", "下午"),
        listOf("顺便") to listOf("问一下", "帮我看看", "带一下"),
        listOf("帮忙") to listOf("看一下", "确认一下", "转发一下"),
        listOf("晚点") to listOf("回复你", "发给你", "联系你", "再说"),
        listOf("回头") to listOf("发给你", "再聊", "联系你", "见"),
        listOf("现在") to listOf("方便吗", "在忙", "过去", "发给你"),
        listOf("准备") to listOf("出发了", "回家", "吃饭", "开会"),
        listOf("正在") to listOf("开会", "处理", "路上", "看"),
        listOf("记得") to listOf("带伞", "早点休息", "吃饭", "告诉我"),
        listOf("注意") to listOf("安全", "保暖", "休息", "身体"),
        listOf("方便") to listOf("聊一下吗", "发我一下吗", "的话告诉我"),
        listOf("什么时候") to listOf("方便", "有空", "出发", "能好"),
        listOf("怎么") to listOf("样", "办", "回事", "弄"),
        listOf("为什么") to listOf("会这样", "不行", "这么慢"),
        listOf("可以") to listOf("的", "，没问题", "试试", "发我一下吗"),
        listOf("不用") to listOf("客气", "谢", "着急", "麻烦了"),
        listOf("辛苦") to listOf("你了", "了，早点休息"),
        listOf("感谢") to listOf("你的帮助", "支持", "，辛苦了")
    )

    fun predict(
        ctx: PredictionContextSnapshot,
        maxResults: Int = 2
    ): List<String> {
        val cap = maxResults.coerceAtMost(2)
        if (cap <= 0 || !ctx.canTrigger) return emptyList()
        val results = LinkedHashSet<String>()

        fun addAll(items: List<String>) {
            for (item in items) {
                if (results.size >= cap) return
                if (ctx.afterPrefix.isNotEmpty() && ctx.afterPrefix.startsWith(item)) continue
                if (item == ctx.previousClause || item == ctx.currentClause) continue
                results.add(item)
            }
        }

        when (ctx.trailingPunctuation) {
            TrailingPunctuation.COMMA_PAUSE -> {
                val prev = ctx.previousClause
                for ((triggers, continuations) in COMMA_RULES) {
                    if (triggers.any { prev.endsWith(it) }) {
                        addAll(continuations)
                        if (results.size >= cap) break
                    }
                }
            }
            TrailingPunctuation.SENTENCE_END -> {
                val prev = ctx.previousClause
                val isQuestion = ctx.trailingPunctChar == '？' || ctx.trailingPunctChar == '?' ||
                    prev.endsWith("吗") || prev.endsWith("呢")
                val rules = if (isQuestion) QUESTION_RULES else STATEMENT_END_RULES
                for ((triggers, continuations) in rules) {
                    if (triggers.any { prev.endsWith(it) }) {
                        addAll(continuations)
                        if (results.size >= cap) break
                    }
                }
                if (results.isEmpty() && isQuestion && ctx.scene == InputScene.CHAT) {
                    addAll(listOf("方便回我一下", "你看行不行"))
                }
            }
            TrailingPunctuation.NONE -> {
                val cur = ctx.currentClause
                for ((triggers, continuations) in MID_CLAUSE_RULES) {
                    if (triggers.any { cur.endsWith(it) }) {
                        addAll(continuations)
                        if (results.size >= cap) break
                    }
                }
            }
            else -> Unit
        }

        return results.toList()
    }
}
