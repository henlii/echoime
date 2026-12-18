/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * 手机 26 键触控空间概率模型与个体键心偏移自学习（参考 Gboard 2022 Spatial Model Personalization、
 * Mozc ProbableKeyEvent 与 HeliBoard ProximityInfo）。
 *
 * 1. 每次抬手时按触点到本键及邻键「个性化中心」的归一化平方距离，生成最多 2 个备选字母及连续代价；
 * 2. 对正常确认的按键以小步长 EMA 更新该键的个人偏移均值 (dx, dy)（按横竖屏隔离、严格限幅防漂移）；
 * 3. 若按键后立刻退格并在 1.5 秒内改按邻键，则丢弃误触样本并将改按键的中心轻微拉向刚才的误触点。
 */
object EchoSpatialTouchModel {

    data class KeyBox(
        val ch: Char,
        val left: Float,
        val top: Float,
        val right: Float,
        val bottom: Float
    ) {
        val width: Float get() = (right - left).coerceAtLeast(1f)
        val height: Float get() = (bottom - top).coerceAtLeast(1f)
        val centerX: Float get() = (left + right) * 0.5f
        val centerY: Float get() = (top + bottom) * 0.5f
    }

    private data class PendingTap(
        val ch: Char,
        val touchX: Float,
        val touchY: Float,
        val box: KeyBox,
        val landscape: Boolean,
        val atMs: Long
    )

    private const val PREF_NAME = "echoime_spatial_touch_offsets"
    private const val MAX_OFFSET_X = 0.26f
    private const val MAX_OFFSET_Y = 0.20f
    private const val CONFIRM_ALPHA = 0.04f
    private const val RETYPE_ALPHA = 0.08f
    private const val FLUSH_EVERY_UPDATES = 12
    private const val BACKSPACE_WINDOW_MS = 2_000L
    private const val RETYPE_WINDOW_MS = 1_500L

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val ioScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    private val lock = Any()
    private val offsets = HashMap<String, FloatArray>(52)
    private var prefs: SharedPreferences? = null
    private var loadRequested = false
    private var dirtyCount = 0
    private var pendingTap: PendingTap? = null
    private var deletedTap: PendingTap? = null

    private fun offsetKey(ch: Char, landscape: Boolean): String =
        (if (landscape) "l_" else "p_") + ch.lowercaseChar()

    fun ensureLoaded(context: Context) {
        val appCtx = context.applicationContext
        synchronized(lock) {
            if (loadRequested) return
            loadRequested = true
        }
        ioScope.launch {
            val sp = appCtx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
            val loaded = HashMap<String, FloatArray>(52)
            for (land in listOf(false, true)) {
                for (c in 'a'..'z') {
                    val key = offsetKey(c, land)
                    val raw = sp.getString(key, null) ?: continue
                    val parts = raw.split(',')
                    if (parts.size == 2) {
                        val dx = parts[0].toFloatOrNull()?.coerceIn(-MAX_OFFSET_X, MAX_OFFSET_X) ?: continue
                        val dy = parts[1].toFloatOrNull()?.coerceIn(-MAX_OFFSET_Y, MAX_OFFSET_Y) ?: continue
                        loaded[key] = floatArrayOf(dx, dy)
                    }
                }
            }
            synchronized(lock) {
                prefs = sp
                for ((k, v) in loaded) {
                    offsets.putIfAbsent(k, v)
                }
            }
        }
    }

    /** 仅测试用：重置内存状态。 */
    internal fun resetForTest() {
        synchronized(lock) {
            offsets.clear()
            dirtyCount = 0
            pendingTap = null
            deletedTap = null
        }
    }

    internal fun offsetOf(ch: Char, landscape: Boolean = false): Pair<Float, Float> = synchronized(lock) {
        val arr = offsets[offsetKey(ch, landscape)]
        if (arr == null) 0f to 0f else arr[0] to arr[1]
    }

    /**
     * 评估本次按键触点并生成给 wowtype-core 的空间备选串（如 `"r:1350,w:3800"`）。
     * 同时把上一次尚未退格的按键视为确认，更新其个人键心偏移。
     */
    fun onLetterTap(
        primaryChar: Char,
        touchX: Float,
        touchY: Float,
        boxes: Map<Char, KeyBox>,
        landscape: Boolean = false,
        nowMs: Long = System.currentTimeMillis()
    ): String {
        val ch = primaryChar.lowercaseChar()
        if (ch !in 'a'..'z') return ""
        val primaryBox = boxes[ch] ?: return ""
        if (primaryBox.right <= primaryBox.left || primaryBox.bottom <= primaryBox.top) return ""

        synchronized(lock) {
            // 1. 若上一次按键未被退格且同屏幕方向，纳入个人键心偏移 EMA
            pendingTap?.let { prev ->
                if (prev.landscape == landscape) {
                    applyOffsetSampleLocked(prev.ch, prev.touchX, prev.touchY, prev.box, prev.landscape, CONFIRM_ALPHA)
                }
                pendingTap = null
            }

            // 2. 若刚按过退格并在短时间内同方向改按另一个邻键，把改按键的中心轻微拉向刚才的误触点
            deletedTap?.let { del ->
                if (del.landscape == landscape && nowMs - del.atMs <= RETYPE_WINDOW_MS && del.ch != ch) {
                    val distX = abs(del.touchX - primaryBox.centerX) / primaryBox.width
                    val distY = abs(del.touchY - primaryBox.centerY) / primaryBox.height
                    if (distX <= 1.35f && distY <= 1.25f) {
                        applyOffsetSampleLocked(ch, del.touchX, del.touchY, primaryBox, landscape, RETYPE_ALPHA)
                    }
                }
                deletedTap = null
            }

            // 3. 按当前个性化键心计算本次触点到主按键与相邻按键的归一化平方距离
            val pOff = offsets[offsetKey(ch, landscape)]
            val pcx = primaryBox.centerX + (pOff?.get(0) ?: 0f) * primaryBox.width
            val pcy = primaryBox.centerY + (pOff?.get(1) ?: 0f) * primaryBox.height
            val pdx = (touchX - pcx) / primaryBox.width
            val pdy = (touchY - pcy) / primaryBox.height
            val primaryD2 = pdx * pdx + pdy * pdy
            val gdx = (touchX - primaryBox.centerX) / primaryBox.width
            val gdy = (touchY - primaryBox.centerY) / primaryBox.height
            val geoD2 = gdx * gdx + gdy * gdy

            pendingTap = PendingTap(ch, touchX, touchY, primaryBox, landscape, nowMs)
            // 同时满足相对个性化中心与几何中心均在安全区内才跳过，防止大偏移按键在物理边缘漏掉纠偏
            if (primaryD2 <= 0.12f && geoD2 <= 0.16f) return ""

            val scoredAlts = ArrayList<Pair<Char, Int>>(4)
            for ((altCh, box) in boxes) {
                if (altCh == ch || altCh !in 'a'..'z') continue
                if (box.right <= box.left || box.bottom <= box.top) continue
                // 只考虑物理紧邻按键（水平 <= 1.65 键宽，垂直 <= 1.45 键高）
                if (abs(box.centerX - primaryBox.centerX) > primaryBox.width * 1.65f) continue
                if (abs(box.centerY - primaryBox.centerY) > primaryBox.height * 1.45f) continue
                val aOff = offsets[offsetKey(altCh, landscape)]
                val acx = box.centerX + (aOff?.get(0) ?: 0f) * box.width
                val acy = box.centerY + (aOff?.get(1) ?: 0f) * box.height
                val adx = (touchX - acx) / box.width
                val ady = (touchY - acy) / box.height
                val altD2 = adx * adx + ady * ady
                val delta = (altD2 - primaryD2).coerceAtLeast(0f)
                // 仅在触点贴近邻键边缘时注入空间备选，中心区交给常规离散纠错
                if (delta > 0.72f) continue
                val costMilli = (800f + delta * 4200f).roundToInt().coerceIn(800, 6200)
                scoredAlts.add(altCh to costMilli)
            }

            if (scoredAlts.isEmpty()) return ""
            scoredAlts.sortBy { it.second }
            return scoredAlts.take(2).joinToString(",") { "${it.first}:${it.second}" }
        }
    }

    /** 按下退格键：放弃刚按下的未确认样本，并保留为潜在改按纠偏样本。 */
    fun onBackspacePressed(nowMs: Long = System.currentTimeMillis()) {
        synchronized(lock) {
            val prev = pendingTap
            pendingTap = null
            if (prev != null && nowMs - prev.atMs <= BACKSPACE_WINDOW_MS) {
                deletedTap = prev.copy(atMs = nowMs)
            } else {
                deletedTap = null
            }
        }
    }

    /** 空格/回车/选词上屏时确认最后一次按键样本。 */
    fun confirmPendingTap() {
        synchronized(lock) {
            pendingTap?.let { prev ->
                applyOffsetSampleLocked(prev.ch, prev.touchX, prev.touchY, prev.box, prev.landscape, CONFIRM_ALPHA)
                pendingTap = null
            }
            deletedTap = null
        }
    }

    /** 键盘挂载/收起或屏幕方向切换时清空跨态临时样本，并在收起时落盘脏数据。 */
    fun onSessionBoundary(flush: Boolean) {
        synchronized(lock) {
            pendingTap = null
            deletedTap = null
            if (flush && dirtyCount > 0) {
                dirtyCount = 0
                flushLocked()
            }
        }
    }

    private fun applyOffsetSampleLocked(
        ch: Char,
        touchX: Float,
        touchY: Float,
        box: KeyBox,
        landscape: Boolean,
        alpha: Float
    ) {
        val rawDx = (touchX - box.centerX) / box.width
        val rawDy = (touchY - box.centerY) / box.height
        if (abs(rawDx) > 0.85f || abs(rawDy) > 0.85f) return
        val clampedDx = rawDx.coerceIn(-MAX_OFFSET_X, MAX_OFFSET_X)
        val clampedDy = rawDy.coerceIn(-MAX_OFFSET_Y, MAX_OFFSET_Y)
        val key = offsetKey(ch, landscape)
        val cur = offsets.getOrPut(key) { floatArrayOf(0f, 0f) }
        cur[0] = (cur[0] * (1f - alpha) + clampedDx * alpha).coerceIn(-MAX_OFFSET_X, MAX_OFFSET_X)
        cur[1] = (cur[1] * (1f - alpha) + clampedDy * alpha).coerceIn(-MAX_OFFSET_Y, MAX_OFFSET_Y)
        dirtyCount++
        if (dirtyCount >= FLUSH_EVERY_UPDATES) {
            dirtyCount = 0
            flushLocked()
        }
    }

    private fun flushLocked() {
        val sp = prefs ?: return
        val snapshot = HashMap<String, String>(offsets.size)
        for ((k, arr) in offsets) {
            snapshot[k] = "${arr[0]},${arr[1]}"
        }
        ioScope.launch {
            val editor = sp.edit()
            for ((k, v) in snapshot) {
                editor.putString(k, v)
            }
            editor.apply()
        }
    }
}
