/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import timber.log.Timber
import kotlin.math.ln

/**
 * 个人历史短句解析与打分纯逻辑（无 Android 依赖，便于 JVM 单元测试）。
 */
object EchoPredictionHistoryLogic {

    data class ExtractedTransition(
        val prevKey: String,
        val punctGroup: String,
        val nextClause: String
    )

    data class ExtractedRecords(
        val phrases: List<String>,
        val transitions: List<ExtractedTransition>
    )

    data class ScoredCandidate(
        val text: String,
        val score: Double
    )

    private const val MIN_CLAUSE_LEN = 2
    private const val MAX_CLAUSE_LEN = 24
    private const val HALF_LIFE_DAYS = 14.0
    private const val MS_PER_DAY = 86_400_000.0

    fun punctGroupName(punct: TrailingPunctuation): String = punct.name

    /**
     * 将一段已上屏文本按标点拆分为合法中文分句及相邻分句转移对。
     */
    fun extractRecords(fullText: String): ExtractedRecords {
        if (fullText.isBlank()) return ExtractedRecords(emptyList(), emptyList())

        val segments = mutableListOf<Pair<String, TrailingPunctuation>>()
        val buf = StringBuilder()
        for (ch in fullText) {
            if (EchoPredictionContextParser.isZeroWidth(ch)) continue
            val p = EchoPredictionContextParser.classifyPunctuation(ch)
            if (p != TrailingPunctuation.NONE) {
                val clause = buf.toString().trim()
                if (clause.isNotEmpty()) {
                    segments.add(clause to p)
                }
                buf.setLength(0)
            } else {
                buf.append(ch)
            }
        }
        val tail = buf.toString().trim()
        if (tail.isNotEmpty()) {
            segments.add(tail to TrailingPunctuation.NONE)
        }

        val phrases = LinkedHashSet<String>()
        val transitions = mutableListOf<ExtractedTransition>()

        for ((clause, _) in segments) {
            if (isValidPhrase(clause)) {
                phrases.add(clause)
            }
        }

        for (i in 0 until segments.size - 1) {
            val (prevClause, punct) = segments[i]
            val (nextClause, _) = segments[i + 1]
            if (punct == TrailingPunctuation.NONE) continue
            if (!isValidPhrase(prevClause) || !isValidPhrase(nextClause)) continue
            val group = punctGroupName(punct)
            transitions.add(ExtractedTransition(prevClause, group, nextClause))
            // 较长前句额外记录 3 字和 2 字尾键，提升泛化命中率
            if (prevClause.length > 4) {
                val tail3 = prevClause.takeLast(3)
                if (EchoPredictionContextParser.containsCjk(tail3)) {
                    transitions.add(ExtractedTransition(tail3, group, nextClause))
                }
                val tail2 = prevClause.takeLast(2)
                if (EchoPredictionContextParser.containsCjk(tail2)) {
                    transitions.add(ExtractedTransition(tail2, group, nextClause))
                }
            }
        }

        return ExtractedRecords(phrases.toList(), transitions)
    }

    fun isValidPhrase(text: String): Boolean {
        val t = text.trim()
        if (t.length !in MIN_CLAUSE_LEN..MAX_CLAUSE_LEN) return false
        if (!EchoPredictionContextParser.containsCjk(t)) return false
        return !EchoPredictionContextParser.isSensitiveForHistory(t)
    }

    /**
     * 计算个人历史候选综合得分：频次对数 × 时间衰减 × 匹配权重 × 同应用加权。
     */
    fun score(
        count: Int,
        lastUsedMs: Long,
        nowMs: Long,
        matchWeight: Double,
        sameApp: Boolean
    ): Double {
        val safeCount = count.coerceAtLeast(1)
        val ageDays = ((nowMs - lastUsedMs).coerceAtLeast(0L)) / MS_PER_DAY
        val recencyDecay = 1.0 / (1.0 + ageDays / HALF_LIFE_DAYS)
        val appBoost = if (sameApp) 1.25 else 1.0
        return ln(1.0 + safeCount) * recencyDecay * matchWeight * appBoost
    }

    /**
     * 对 LIKE 查询前缀转义通配符，配合 ESCAPE '\' 使用。
     */
    fun escapeLikePrefix(prefix: String): String {
        val sb = StringBuilder(prefix.length + 4)
        for (c in prefix) {
            if (c == '\\' || c == '%' || c == '_') {
                sb.append('\\')
            }
            sb.append(c)
        }
        return sb.toString()
    }

    /**
     * 为标点后的前句构造由长到短的查询键及对应匹配权重。
     */
    fun buildTransitionQueryKeys(previousClause: String): List<Pair<String, Double>> {
        val trimmed = previousClause.trim()
        if (trimmed.isEmpty()) return emptyList()
        val keys = LinkedHashMap<String, Double>()
        keys[trimmed] = 1.0
        if (trimmed.length > 4) {
            keys.putIfAbsent(trimmed.takeLast(4), 0.85)
        }
        if (trimmed.length > 3) {
            keys.putIfAbsent(trimmed.takeLast(3), 0.72)
        }
        if (trimmed.length > 2) {
            keys.putIfAbsent(trimmed.takeLast(2), 0.55)
        }
        return keys.entries.map { it.key to it.value }
    }
}

data class UserStyleSamples(
    val appPhrases: List<String>,
    val globalPhrases: List<String>
)

/**
 * 第二层：基于本地 SQLite 的个人历史短句与分句转移库。
 * 仅存于应用私有目录，支持时间衰减、同应用加权、容量自动修剪与一键清空。
 */
class EchoPredictionHistoryStore private constructor(context: Context) :
    SQLiteOpenHelper(context.applicationContext, DB_NAME, null, DB_VERSION) {

    init {
        setWriteAheadLoggingEnabled(true)
    }

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS $TABLE_PHRASES (
                phrase TEXT PRIMARY KEY,
                count INTEGER NOT NULL,
                last_used_ms INTEGER NOT NULL,
                last_app TEXT NOT NULL
            )
            """.trimIndent()
        )
        db.execSQL(
            "CREATE INDEX IF NOT EXISTS idx_phrases_last_used ON $TABLE_PHRASES(last_used_ms)"
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS $TABLE_TRANSITIONS (
                prev_key TEXT NOT NULL,
                punct_group TEXT NOT NULL,
                next_clause TEXT NOT NULL,
                count INTEGER NOT NULL,
                last_used_ms INTEGER NOT NULL,
                last_app TEXT NOT NULL,
                PRIMARY KEY(prev_key, punct_group, next_clause)
            )
            """.trimIndent()
        )
        db.execSQL(
            "CREATE INDEX IF NOT EXISTS idx_transitions_lookup ON $TABLE_TRANSITIONS(prev_key, punct_group)"
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        // 首次建表版本为 1
    }

    @Synchronized
    fun recordText(
        fullText: String,
        appPackage: String,
        nowMs: Long = System.currentTimeMillis(),
        weight: Int = 1
    ) {
        val extracted = EchoPredictionHistoryLogic.extractRecords(fullText)
        if (extracted.phrases.isEmpty() && extracted.transitions.isEmpty()) return
        val safeWeight = weight.coerceIn(1, 5)
        val safeApp = appPackage.take(64)
        runCatching {
            val db = writableDatabase
            db.beginTransaction()
            try {
                for (phrase in extracted.phrases) {
                    upsertPhrase(db, phrase, safeWeight, nowMs, safeApp)
                }
                for (tr in extracted.transitions) {
                    upsertTransition(db, tr.prevKey, tr.punctGroup, tr.nextClause, safeWeight, nowMs, safeApp)
                }
                pruneIfNeeded(db)
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.recordText failed")
        }
    }

    @Synchronized
    fun recordPredictionAccepted(
        ctx: PredictionContextSnapshot,
        selected: String,
        nowMs: Long = System.currentTimeMillis()
    ) {
        val cleanSelected = selected.trim()
        if (cleanSelected.isEmpty()) return
        val safeApp = ctx.appPackage.take(64)
        runCatching {
            val db = writableDatabase
            db.beginTransaction()
            try {
                if (EchoPredictionHistoryLogic.isValidPhrase(cleanSelected)) {
                    upsertPhrase(db, cleanSelected, 2, nowMs, safeApp)
                }
                if (ctx.trailingPunctuation != TrailingPunctuation.NONE && ctx.previousClause.isNotEmpty()) {
                    val prev = ctx.previousClause.trim()
                    val group = EchoPredictionHistoryLogic.punctGroupName(ctx.trailingPunctuation)
                    if (EchoPredictionHistoryLogic.isValidPhrase(prev) &&
                        EchoPredictionHistoryLogic.isValidPhrase(cleanSelected)
                    ) {
                        upsertTransition(db, prev, group, cleanSelected, 2, nowMs, safeApp)
                        if (prev.length > 4) {
                            upsertTransition(db, prev.takeLast(3), group, cleanSelected, 1, nowMs, safeApp)
                            upsertTransition(db, prev.takeLast(2), group, cleanSelected, 1, nowMs, safeApp)
                        }
                    }
                } else if (ctx.currentClause.isNotEmpty()) {
                    val combined = ctx.currentClause + cleanSelected
                    if (EchoPredictionHistoryLogic.isValidPhrase(combined)) {
                        upsertPhrase(db, combined, 2, nowMs, safeApp)
                    }
                }
                pruneIfNeeded(db)
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.recordPredictionAccepted failed")
        }
    }

    @Synchronized
    fun query(
        ctx: PredictionContextSnapshot,
        maxResults: Int = 6,
        nowMs: Long = System.currentTimeMillis()
    ): List<String> {
        if (maxResults <= 0 || !ctx.canTrigger) return emptyList()
        val scoredMap = HashMap<String, Double>()
        runCatching {
            val db = readableDatabase
            if (ctx.trailingPunctuation != TrailingPunctuation.NONE) {
                queryTransitions(
                    db = db,
                    previousClause = ctx.previousClause,
                    punctGroup = EchoPredictionHistoryLogic.punctGroupName(ctx.trailingPunctuation),
                    currentApp = ctx.appPackage,
                    nowMs = nowMs,
                    baseWeight = 1.0,
                    out = scoredMap
                )
            } else if (ctx.currentClause.isNotEmpty()) {
                queryPhraseCompletions(
                    db = db,
                    currentClause = ctx.currentClause,
                    currentApp = ctx.appPackage,
                    nowMs = nowMs,
                    out = scoredMap
                )
                queryTransitions(
                    db = db,
                    previousClause = ctx.currentClause,
                    punctGroup = null,
                    currentApp = ctx.appPackage,
                    nowMs = nowMs,
                    baseWeight = 0.6,
                    out = scoredMap
                )
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.query failed")
        }
        return scoredMap.entries
            .asSequence()
            .filter { (text, _) ->
                text.isNotEmpty() &&
                    (ctx.afterPrefix.isEmpty() || !ctx.afterPrefix.startsWith(text))
            }
            .sortedByDescending { it.value }
            .take(maxResults)
            .map { it.key }
            .toList()
    }

    @Synchronized
    fun queryStyleSamplesForApp(
        appPackage: String,
        maxAppSamples: Int = 24,
        maxGlobalSamples: Int = 24
    ): UserStyleSamples {
        val appList = LinkedHashSet<String>()
        val globalList = LinkedHashSet<String>()
        runCatching {
            val db = readableDatabase
            val safeApp = appPackage.trim().take(64)
            if (safeApp.isNotEmpty() && maxAppSamples > 0) {
                db.rawQuery(
                    """
                    SELECT phrase
                    FROM $TABLE_PHRASES
                    WHERE last_app = ?
                    ORDER BY count DESC, last_used_ms DESC
                    LIMIT ?
                    """.trimIndent(),
                    arrayOf(safeApp, (maxAppSamples * 2).toString())
                ).use { cursor ->
                    while (cursor.moveToNext() && appList.size < maxAppSamples) {
                        val raw = cursor.getString(0).orEmpty().trim()
                        if (raw.isEmpty() || EchoPredictionContextParser.hasSecretPattern(raw)) continue
                        val safe = EchoPredictionContextParser.maskSensitiveForCloud(raw).trim()
                        if (safe.length in 2..24) appList.add(safe)
                    }
                }
            }
            if (appList.size < 16 && maxGlobalSamples > 0) {
                db.rawQuery(
                    """
                    SELECT phrase
                    FROM $TABLE_PHRASES
                    ORDER BY count DESC, last_used_ms DESC
                    LIMIT ?
                    """.trimIndent(),
                    arrayOf((maxGlobalSamples * 3).toString())
                ).use { cursor ->
                    while (cursor.moveToNext() && globalList.size < maxGlobalSamples) {
                        val raw = cursor.getString(0).orEmpty().trim()
                        if (raw.isEmpty() || EchoPredictionContextParser.hasSecretPattern(raw)) continue
                        val safe = EchoPredictionContextParser.maskSensitiveForCloud(raw).trim()
                        if (safe.length in 2..24 && safe !in appList) {
                            globalList.add(safe)
                        }
                    }
                }
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.queryStyleSamplesForApp failed")
        }
        return UserStyleSamples(appList.toList(), globalList.toList())
    }

    @Synchronized
    fun queryAllStyleSamples(maxTotal: Int = 60): List<String> {
        if (maxTotal <= 0) return emptyList()
        val list = LinkedHashSet<String>()
        runCatching {
            val db = readableDatabase
            db.rawQuery(
                """
                SELECT phrase
                FROM $TABLE_PHRASES
                ORDER BY count DESC, last_used_ms DESC
                LIMIT ?
                """.trimIndent(),
                arrayOf((maxTotal * 2).toString())
            ).use { cursor ->
                while (cursor.moveToNext() && list.size < maxTotal) {
                    val raw = cursor.getString(0).orEmpty().trim()
                    if (raw.isEmpty() || EchoPredictionContextParser.hasSecretPattern(raw)) continue
                    val safe = EchoPredictionContextParser.maskSensitiveForCloud(raw).trim()
                    if (safe.length in 2..24) list.add(safe)
                }
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.queryAllStyleSamples failed")
        }
        return list.toList()
    }

    @Synchronized
    fun stats(): Pair<Int, Int> {
        return runCatching {
            val db = readableDatabase
            val phrases = queryCount(db, TABLE_PHRASES)
            val transitions = queryCount(db, TABLE_TRANSITIONS)
            phrases to transitions
        }.getOrDefault(0 to 0)
    }

    @Synchronized
    fun clearAll() {
        runCatching {
            val db = writableDatabase
            db.beginTransaction()
            try {
                db.delete(TABLE_PHRASES, null, null)
                db.delete(TABLE_TRANSITIONS, null, null)
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
        }.onFailure {
            Timber.w(it, "EchoPredictionHistoryStore.clearAll failed")
        }
    }

    private fun upsertPhrase(
        db: SQLiteDatabase,
        phrase: String,
        delta: Int,
        nowMs: Long,
        app: String
    ) {
        db.execSQL(
            """
            INSERT INTO $TABLE_PHRASES(phrase, count, last_used_ms, last_app)
            VALUES(?, ?, ?, ?)
            ON CONFLICT(phrase) DO UPDATE SET
                count = count + excluded.count,
                last_used_ms = excluded.last_used_ms,
                last_app = excluded.last_app
            """.trimIndent(),
            arrayOf<Any>(phrase, delta, nowMs, app)
        )
    }

    private fun upsertTransition(
        db: SQLiteDatabase,
        prevKey: String,
        punctGroup: String,
        nextClause: String,
        delta: Int,
        nowMs: Long,
        app: String
    ) {
        db.execSQL(
            """
            INSERT INTO $TABLE_TRANSITIONS(prev_key, punct_group, next_clause, count, last_used_ms, last_app)
            VALUES(?, ?, ?, ?, ?, ?)
            ON CONFLICT(prev_key, punct_group, next_clause) DO UPDATE SET
                count = count + excluded.count,
                last_used_ms = excluded.last_used_ms,
                last_app = excluded.last_app
            """.trimIndent(),
            arrayOf<Any>(prevKey, punctGroup, nextClause, delta, nowMs, app)
        )
    }

    private fun queryPhraseCompletions(
        db: SQLiteDatabase,
        currentClause: String,
        currentApp: String,
        nowMs: Long,
        out: MutableMap<String, Double>
    ) {
        val prefixes = mutableListOf(currentClause to 1.0)
        if (currentClause.length > 3) {
            prefixes.add(currentClause.takeLast(3) to 0.72)
        }
        if (currentClause.length > 2) {
            prefixes.add(currentClause.takeLast(2) to 0.58)
        }
        for ((prefix, weight) in prefixes) {
            val escaped = EchoPredictionHistoryLogic.escapeLikePrefix(prefix) + "%"
            db.rawQuery(
                """
                SELECT phrase, count, last_used_ms, last_app
                FROM $TABLE_PHRASES
                WHERE phrase LIKE ? ESCAPE '\' AND length(phrase) > ?
                ORDER BY count DESC, last_used_ms DESC
                LIMIT 20
                """.trimIndent(),
                arrayOf(escaped, prefix.length.toString())
            ).use { cursor ->
                while (cursor.moveToNext()) {
                    val phrase = cursor.getString(0)
                    val count = cursor.getInt(1)
                    val lastUsed = cursor.getLong(2)
                    val lastApp = cursor.getString(3)
                    if (!phrase.startsWith(prefix) || phrase.length <= prefix.length) continue
                    val remainder = phrase.substring(prefix.length)
                    if (remainder.length !in 1..14) continue
                    val sc = EchoPredictionHistoryLogic.score(
                        count = count,
                        lastUsedMs = lastUsed,
                        nowMs = nowMs,
                        matchWeight = weight,
                        sameApp = currentApp.isNotEmpty() && lastApp == currentApp
                    )
                    val prev = out[remainder]
                    if (prev == null || sc > prev) out[remainder] = sc
                }
            }
        }
    }

    private fun queryTransitions(
        db: SQLiteDatabase,
        previousClause: String,
        punctGroup: String?,
        currentApp: String,
        nowMs: Long,
        baseWeight: Double,
        out: MutableMap<String, Double>
    ) {
        val keys = EchoPredictionHistoryLogic.buildTransitionQueryKeys(previousClause)
        for ((key, keyWeight) in keys) {
            db.rawQuery(
                """
                SELECT punct_group, next_clause, count, last_used_ms, last_app
                FROM $TABLE_TRANSITIONS
                WHERE prev_key = ?
                ORDER BY count DESC, last_used_ms DESC
                LIMIT 20
                """.trimIndent(),
                arrayOf(key)
            ).use { cursor ->
                while (cursor.moveToNext()) {
                    val rowPunct = cursor.getString(0)
                    val nextClause = cursor.getString(1)
                    val count = cursor.getInt(2)
                    val lastUsed = cursor.getLong(3)
                    val lastApp = cursor.getString(4)
                    val punctWeight = when {
                        punctGroup == null -> 0.8
                        rowPunct == punctGroup -> 1.0
                        else -> 0.65
                    }
                    val sc = EchoPredictionHistoryLogic.score(
                        count = count,
                        lastUsedMs = lastUsed,
                        nowMs = nowMs,
                        matchWeight = baseWeight * keyWeight * punctWeight,
                        sameApp = currentApp.isNotEmpty() && lastApp == currentApp
                    )
                    val prev = out[nextClause]
                    if (prev == null || sc > prev) out[nextClause] = sc
                }
            }
        }
    }

    private fun pruneIfNeeded(db: SQLiteDatabase) {
        if (queryCount(db, TABLE_PHRASES) > MAX_ROWS) {
            db.execSQL(
                """
                DELETE FROM $TABLE_PHRASES
                WHERE phrase IN (
                    SELECT phrase FROM $TABLE_PHRASES
                    ORDER BY count ASC, last_used_ms ASC
                    LIMIT ?
                )
                """.trimIndent(),
                arrayOf(PRUNE_BATCH)
            )
        }
        if (queryCount(db, TABLE_TRANSITIONS) > MAX_ROWS) {
            db.execSQL(
                """
                DELETE FROM $TABLE_TRANSITIONS
                WHERE rowid IN (
                    SELECT rowid FROM $TABLE_TRANSITIONS
                    ORDER BY count ASC, last_used_ms ASC
                    LIMIT ?
                )
                """.trimIndent(),
                arrayOf(PRUNE_BATCH)
            )
        }
    }

    private fun queryCount(db: SQLiteDatabase, table: String): Int {
        db.rawQuery("SELECT COUNT(*) FROM $table", null).use { c ->
            return if (c.moveToFirst()) c.getInt(0) else 0
        }
    }

    companion object {
        private const val DB_NAME = "echo_prediction_history.db"
        private const val DB_VERSION = 1
        private const val TABLE_PHRASES = "clause_phrases"
        private const val TABLE_TRANSITIONS = "clause_transitions"
        private const val MAX_ROWS = 3000
        private const val PRUNE_BATCH = 500

        @Volatile
        private var instance: EchoPredictionHistoryStore? = null

        fun getInstance(context: Context): EchoPredictionHistoryStore {
            return instance ?: synchronized(this) {
                instance ?: EchoPredictionHistoryStore(context.applicationContext).also {
                    instance = it
                }
            }
        }
    }
}
