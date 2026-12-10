/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import org.fcitx.fcitx5.android.echoime.rime.EchoPinyinCorrector
import org.junit.Assert.assertTrue
import org.junit.Test

class EchoPinyinCorrectorTest {

    @Test
    fun validPinyinIsNeverModified() {
        val valid = listOf(
            "jiucuo", "nihao", "zhongguo", "weixin", "shurufa",
            "xian", "fangan", "pingguo", "women", "shenme", "zhege"
        )
        for (raw in valid) {
            assertTrue("expected valid: $raw", EchoPinyinCorrector.canSegmentValidPinyin(raw))
            assertTrue("must not touch valid: $raw", EchoPinyinCorrector.repairBrokenPinyin(raw).isEmpty())
        }
    }

    @Test
    fun brokenTyposAreRepaired() {
        val cases = listOf(
            "jiucup" to "jiucuo",
            "womwn" to "women",
            "shenmr" to "shenme",
            "zhegr" to "zhege",
            "nihoa" to "nihao",
            "pungguo" to "pingguo",
            "xiexiw" to "xiexie",
            "mingtiam" to "mingtian",
            "niihao" to "nihao"
        )
        for ((typo, expected) in cases) {
            val repairs = EchoPinyinCorrector.repairBrokenPinyin(typo)
            assertTrue("expected $typo -> $expected, got $repairs", expected in repairs)
        }
    }
}
