/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.SystemClock
import android.text.InputType
import android.view.inputmethod.EditorInfo
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelSpec
import org.fcitx.fcitx5.android.echoime.ui.EchoVoiceOverlayUi
import org.fcitx.fcitx5.android.echoime.ui.EchoVoicePermissionActivity
import org.fcitx.fcitx5.android.input.dependency.context
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.mechdancer.dependency.Dependent
import org.mechdancer.dependency.UniqueComponent
import org.mechdancer.dependency.manager.ManagedHandler
import org.mechdancer.dependency.manager.managedHandler
import timber.log.Timber
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicReference

/**
 * 键盘内按住空格语音输入总控：
 * - 离线流式模型（ONLINE_TRANSDUCER）：按下即拉起 :voice 流式会话，边录边按 160ms 送帧解码，松手仅冲刷尾音；
 * - 离线整句模型（SenseVoice / Moonshine）：按下即后台预热加载模型，把加载耗时藏进说话期间；
 * - 可选 LLM 润色：先预上屏原始转写草稿降低等待感，润色完成后无缝替换，失败自动回退原句。
 */
class EchoVoiceController :
    UniqueComponent<EchoVoiceController>(), Dependent, ManagedHandler by managedHandler() {

    private val context by manager.context()
    private val service by manager.inputMethodService()

    val overlayUi: EchoVoiceOverlayUi by lazy { EchoVoiceOverlayUi(context) }

    private val recorder = EchoAudioRecorder()
    private val voicePrefs get() = AppPrefs.getInstance().echoVoice

    @Volatile
    private var inCancelZone = false
    private var activeJob: Job? = null
    private var previewJob: Job? = null
    private var autoHideJob: Job? = null
    private var hasVoiceComposing = false
    private var fcitxResetForVoice = false
    private val voiceRunGen = java.util.concurrent.atomic.AtomicLong(0L)

    private data class EditorSessionKey(
        val packageName: String?,
        val fieldId: Int,
        val inputType: Int,
        val fieldName: String?
    )

    private var activeStreamSession: EchoOfflineAsrClient.StreamSession? = null
    private var activeOfflineModel: Pair<EchoOfflineModelSpec, EchoOfflineAsrModelLocator.ResolvedAsrModelFiles>? = null
    private var voiceStartSessionKey: EditorSessionKey? = null
    private val streamBufferLock = Any()
    private val streamAccumulator = ByteArrayOutputStream(STREAM_CHUNK_BYTES * 2)

    private fun currentEditorSessionKey(): EditorSessionKey? {
        val info = service.currentInputEditorInfo ?: return null
        return EditorSessionKey(
            packageName = info.packageName,
            fieldId = info.fieldId,
            inputType = info.inputType,
            fieldName = info.fieldName
        )
    }

    private fun isPasswordEditor(info: EditorInfo?): Boolean {
        if (info == null) return false
        val cls = info.inputType and InputType.TYPE_MASK_CLASS
        val variation = info.inputType and InputType.TYPE_MASK_VARIATION
        return when (cls) {
            InputType.TYPE_CLASS_TEXT -> variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
            else -> false
        }
    }

    private suspend fun <T> runCancellableIo(block: (onCancelReady: ((() -> Unit) -> Unit)) -> T): T =
        withContext(Dispatchers.IO) {
            val cancelRef = AtomicReference<(() -> Unit)?>(null)
            val job = currentCoroutineContext()[Job]
            val handle = job?.invokeOnCompletion { cause ->
                if (cause != null) cancelRef.get()?.invoke()
            }
            try {
                block { cancelFn ->
                    cancelRef.set(cancelFn)
                    if (job?.isActive == false) {
                        cancelFn()
                    }
                }
            } finally {
                handle?.dispose()
                cancelRef.set(null)
            }
        }

    fun onVoiceTapToggle() {
        if (recorder.isRecording()) {
            onVoiceHoldEnd(cancel = false)
        } else {
            onVoiceHoldStart()
        }
    }

    fun onVoiceHoldStart() {
        autoHideJob?.cancel()
        if (activeJob?.isActive == true) {
            return
        }
        voiceRunGen.incrementAndGet()
        inCancelZone = false
        hasVoiceComposing = false
        fcitxResetForVoice = false
        previewJob?.cancel()
        previewJob = null
        cancelActiveStreamSession()
        activeOfflineModel = null
        voiceStartSessionKey = currentEditorSessionKey()

        val hasMic = ContextCompat.checkSelfPermission(
            service,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        if (!hasMic) {
            showTransientHint(service.getString(R.string.echo_voice_need_permission))
            val intent = Intent(service, EchoVoicePermissionActivity::class.java).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            runCatching { service.startActivity(intent) }
            return
        }

        val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
        val livePreview = voicePrefs.livePreviewEnabled.getValue()
        var streamSession: EchoOfflineAsrClient.StreamSession? = null
        if (isOfflineMode) {
            val active = EchoOfflineModelManager.resolveActiveAsrModel(service)
            if (active == null) {
                showTransientHint(service.getString(R.string.echo_voice_need_offline_model))
                return
            }
            activeOfflineModel = active
            if (active.first.asrArch == EchoAsrModelArch.ONLINE_TRANSDUCER) {
                streamSession = EchoOfflineAsrClient.beginStreamSession(
                    context = service,
                    modelSpec = active.first,
                    files = active.second,
                    onPartial = if (livePreview) {
                        { partialText ->
                            if (recorder.isRecording() && !inCancelZone && partialText.isNotEmpty()) {
                                updateComposingPreview(partialText)
                            }
                        }
                    } else {
                        null
                    }
                )
                activeStreamSession = streamSession
            } else {
                // 非流式整句模型在说话期间立刻后台预热，避免松手后再冷加载
                EchoOfflineAsrClient.warmup(service, active.first, active.second)
            }
        } else {
            val asrPrimary = voicePrefs.asrPrimaryUrl.getValue().trim()
            if (asrPrimary.isEmpty()) {
                showTransientHint(service.getString(R.string.echo_voice_need_config))
                return
            }
        }

        overlayUi.showRecording(0L, inCancelZone = false)
        val pcmChunkCallback: ((ByteArray, Int) -> Unit)? = if (streamSession != null) {
            { chunk, len ->
                val toFlush: ByteArray? = synchronized(streamBufferLock) {
                    streamAccumulator.write(chunk, 0, len)
                    if (streamAccumulator.size() >= STREAM_CHUNK_BYTES) {
                        val bytes = streamAccumulator.toByteArray()
                        streamAccumulator.reset()
                        bytes
                    } else {
                        null
                    }
                }
                if (toFlush != null) {
                    streamSession.offerChunk(toFlush, wantPartial = livePreview)
                }
            }
        } else {
            null
        }

        val startResult = recorder.start(
            onAmplitude = { level, elapsedMs ->
                service.lifecycleScope.launch(Dispatchers.Main) {
                    if (recorder.isRecording()) {
                        overlayUi.updateAmplitude(level, elapsedMs, inCancelZone)
                    }
                }
            },
            onAutoLimitReached = {
                service.lifecycleScope.launch(Dispatchers.Main) {
                    onVoiceHoldEnd(cancel = false)
                }
            },
            onPcmChunk = pcmChunkCallback
        )
        startResult.onSuccess {
            if (livePreview && streamSession == null) {
                startLivePreviewLoop()
            }
        }.onFailure { err ->
            Timber.w(err, "EchoVoice start recording failed")
            cancelActiveStreamSession()
            showTransientHint(err.message ?: "启动录音失败")
        }
    }

    private fun updateComposingPreview(text: String) {
        if (!fcitxResetForVoice) {
            fcitxResetForVoice = true
            service.postFcitxJob { reset() }
        }
        overlayUi.updateLivePreview(text)
        service.setVoiceComposingPreview(text)
        hasVoiceComposing = true
    }

    private fun startLivePreviewLoop() {
        previewJob?.cancel()
        previewJob = service.lifecycleScope.launch {
            var lastPcmBytes = 0
            var firstPass = true
            val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
            val intervalMs = if (isOfflineMode) OFFLINE_PREVIEW_INTERVAL_MS else LIVE_PREVIEW_INTERVAL_MS
            while (recorder.isRecording()) {
                delay(if (firstPass) FIRST_PREVIEW_DELAY_MS else intervalMs)
                if (!recorder.isRecording() || inCancelZone) {
                    continue
                }
                val minDuration = if (firstPass) 500L else 900L
                val minNewBytes = if (firstPass) FIRST_PREVIEW_MIN_BYTES else LIVE_PREVIEW_MIN_NEW_BYTES
                val snap = withContext(Dispatchers.IO) {
                    recorder.snapshotWav(minDurationMs = minDuration)
                } ?: continue
                if (snap.pcmBytesCount - lastPcmBytes < minNewBytes) {
                    continue
                }
                firstPass = false
                lastPcmBytes = snap.pcmBytesCount
                val text = if (isOfflineMode) {
                    val active = activeOfflineModel ?: EchoOfflineModelManager.resolveActiveAsrModel(service) ?: continue
                    EchoOfflineAsrClient.transcribePcm(
                        context = service,
                        modelSpec = active.first,
                        files = active.second,
                        pcmBytes = snap.pcmBytes,
                        isPreview = true
                    ).getOrNull()?.text?.trim().orEmpty()
                } else {
                    val previewTimeout = minOf(voicePrefs.asrTimeoutSec.getValue(), 8)
                    org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.migrateDefaultsIfNeeded(voicePrefs)
                    val userEnglishPreview = withContext(Dispatchers.IO) {
                        org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.loadUserEnglishWords(limit = 35)
                    }
                    val effectivePreviewPrompt = org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper
                        .buildOnlineAsrPrompt(voicePrefs.asrPrompt.getValue(), userEnglishPreview)
                    runCancellableIo { onCancelReady ->
                        EchoAsrClient(
                            primaryUrl = voicePrefs.asrPrimaryUrl.getValue().trim(),
                            backupUrl = voicePrefs.asrBackupUrl.getValue().trim(),
                            apiKey = voicePrefs.asrApiKey.getValue(),
                            timeoutSec = previewTimeout
                        ).transcribeWav(
                            wavBytes = snap.wavBytes,
                            model = voicePrefs.asrModel.getValue(),
                            language = voicePrefs.asrLanguage.getValue(),
                            prompt = effectivePreviewPrompt,
                            onCancelReady = onCancelReady
                        )
                    }.getOrNull()?.text?.trim().orEmpty()
                }
                if (text.isNotEmpty() && recorder.isRecording() && !inCancelZone) {
                    updateComposingPreview(text)
                }
            }
        }
    }

    private fun clearPreviewIfNeeded() {
        if (hasVoiceComposing) {
            hasVoiceComposing = false
            service.clearVoiceComposingPreview()
        }
        overlayUi.updateLivePreview("")
    }

    private fun cancelActiveStreamSession() {
        activeStreamSession?.cancel()
        activeStreamSession = null
        synchronized(streamBufferLock) {
            streamAccumulator.reset()
        }
    }

    fun onVoiceHoldMove(cancelZone: Boolean) {
        inCancelZone = cancelZone
        if (cancelZone) {
            clearPreviewIfNeeded()
        }
        if (recorder.isRecording()) {
            overlayUi.showRecording(0L, inCancelZone = cancelZone)
        }
    }

    fun onVoiceHoldEnd(cancel: Boolean) {
        previewJob?.cancel()
        previewJob = null
        if (!recorder.isRecording()) {
            cancelActiveStreamSession()
            clearPreviewIfNeeded()
            return
        }
        if (cancel) {
            voiceRunGen.incrementAndGet()
            cancelActiveStreamSession()
            recorder.cancel()
            clearPreviewIfNeeded()
            overlayUi.hide()
            return
        }

        val releaseAtMs = SystemClock.elapsedRealtime()
        val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
        val streamSession = activeStreamSession
        activeStreamSession = null
        val cachedOffline = activeOfflineModel
        val expectedSession = voiceStartSessionKey ?: currentEditorSessionKey()

        overlayUi.showProcessing(service.getString(R.string.echo_voice_transcribing))
        activeJob = service.lifecycleScope.launch {
            val stopResult = withContext(Dispatchers.IO) {
                recorder.stop(encodeWav = !isOfflineMode)
            }
            val stopMs = (SystemClock.elapsedRealtime() - releaseAtMs).coerceAtLeast(0L)
            when (stopResult) {
                EchoAudioRecorder.StopResult.Empty -> {
                    streamSession?.cancel()
                    synchronized(streamBufferLock) { streamAccumulator.reset() }
                    clearPreviewIfNeeded()
                    overlayUi.hide()
                    return@launch
                }
                EchoAudioRecorder.StopResult.TooShort -> {
                    streamSession?.cancel()
                    synchronized(streamBufferLock) { streamAccumulator.reset() }
                    clearPreviewIfNeeded()
                    showTransientHint(service.getString(R.string.echo_voice_too_short))
                    return@launch
                }
                is EchoAudioRecorder.StopResult.Ready -> {
                    runTranscriptionPipeline(
                        stopResult = stopResult,
                        isOfflineMode = isOfflineMode,
                        cachedOffline = cachedOffline,
                        streamSession = streamSession,
                        expectedSession = expectedSession,
                        releaseAtMs = releaseAtMs,
                        stopMs = stopMs
                    )
                }
            }
        }
    }

    private suspend fun runTranscriptionPipeline(
        stopResult: EchoAudioRecorder.StopResult.Ready,
        isOfflineMode: Boolean,
        cachedOffline: Pair<EchoOfflineModelSpec, EchoOfflineAsrModelLocator.ResolvedAsrModelFiles>?,
        streamSession: EchoOfflineAsrClient.StreamSession?,
        expectedSession: EditorSessionKey?,
        releaseAtMs: Long,
        stopMs: Long
    ) {
        org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.migrateDefaultsIfNeeded(voicePrefs)
        val userEnglish = withContext(Dispatchers.IO) {
            org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.loadUserEnglishWords(limit = 40)
        }
        val rawText: String
        if (isOfflineMode) {
            val active = cachedOffline ?: EchoOfflineModelManager.resolveActiveAsrModel(service)
            if (active == null) {
                streamSession?.cancel()
                clearPreviewIfNeeded()
                showTransientHint(service.getString(R.string.echo_voice_need_offline_model))
                return
            }

            var usedStreaming = false
            val offlineResult = if (streamSession != null) {
                val tailBytes = synchronized(streamBufferLock) {
                    val bytes = streamAccumulator.toByteArray()
                    streamAccumulator.reset()
                    bytes
                }
                val streamRes = streamSession.finish(tailBytes)
                if (streamRes.isSuccess) {
                    usedStreaming = true
                    streamRes
                } else {
                    Timber.w(streamRes.exceptionOrNull(), "EchoVoice streaming finish failed, falling back to batch")
                    EchoOfflineAsrClient.transcribePcm(
                        context = service,
                        modelSpec = active.first,
                        files = active.second,
                        pcmBytes = stopResult.pcmBytes,
                        isPreview = false
                    )
                }
            } else {
                EchoOfflineAsrClient.transcribePcm(
                    context = service,
                    modelSpec = active.first,
                    files = active.second,
                    pcmBytes = stopResult.pcmBytes,
                    isPreview = false
                )
            }

            val res = offlineResult.getOrElse { err ->
                Timber.w(err, "EchoVoice offline ASR failed")
                clearPreviewIfNeeded()
                voicePrefs.asrLastStatus.setValue("离线转写失败：${err.message ?: err.javaClass.simpleName}")
                showTransientHint(err.message ?: "离线语音转写失败")
                return
            }
            rawText = res.text.trim()
            if (rawText.isEmpty()) {
                clearPreviewIfNeeded()
                showTransientHint(service.getString(R.string.echo_voice_empty_result))
                return
            }
            val afterReleaseMs = (SystemClock.elapsedRealtime() - releaseAtMs).coerceAtLeast(0L)
            val modeLabel = if (usedStreaming) "离线流式" else "离线转写"
            val decodeLabel = if (usedStreaming) "累计解码" else "识别"
            voicePrefs.asrLastStatus.setValue(
                "上次${modeLabel}成功（${active.first.displayName}，${rawText.length} 字 · 松手耗时 ${afterReleaseMs}ms，停录 ${stopMs}ms，加载 ${res.loadMs}ms，${decodeLabel} ${res.decodeMs}ms）"
            )
        } else {
            val primaryUrl = voicePrefs.asrPrimaryUrl.getValue().trim()
            val backupUrl = voicePrefs.asrBackupUrl.getValue().trim()
            val apiKey = voicePrefs.asrApiKey.getValue()
            val model = voicePrefs.asrModel.getValue()
            val language = voicePrefs.asrLanguage.getValue()
            val prompt = org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper
                .buildOnlineAsrPrompt(voicePrefs.asrPrompt.getValue(), userEnglish)
            val timeoutSec = voicePrefs.asrTimeoutSec.getValue()

            val asrStartMs = SystemClock.elapsedRealtime()
            val asrResult = runCancellableIo { onCancelReady ->
                EchoAsrClient(
                    primaryUrl = primaryUrl,
                    backupUrl = backupUrl,
                    apiKey = apiKey,
                    timeoutSec = timeoutSec
                ).transcribeWav(
                    wavBytes = stopResult.wavBytes,
                    model = model,
                    language = language,
                    prompt = prompt,
                    onCancelReady = onCancelReady
                )
            }
            currentCoroutineContext().ensureActive()
            val asrMs = (SystemClock.elapsedRealtime() - asrStartMs).coerceAtLeast(0L)

            val transcribed = asrResult.getOrElse { err ->
                Timber.w(err, "EchoVoice ASR failed")
                clearPreviewIfNeeded()
                voicePrefs.asrLastStatus.setValue("转写失败：${err.message ?: err.javaClass.simpleName}")
                showTransientHint(err.message ?: "语音转写失败")
                return
            }

            rawText = transcribed.text.trim()
            if (rawText.isEmpty()) {
                clearPreviewIfNeeded()
                showTransientHint(service.getString(R.string.echo_voice_empty_result))
                return
            }
            val afterReleaseMs = (SystemClock.elapsedRealtime() - releaseAtMs).coerceAtLeast(0L)
            voicePrefs.asrLastStatus.setValue(
                "上次在线转写成功（${rawText.length} 字 · 松手耗时 ${afterReleaseMs}ms，停录 ${stopMs}ms，识别 ${asrMs}ms）"
            )
        }

        var finalText = rawText
        if (voicePrefs.llmPostProcessEnabled.getValue()) {
            val resolved = org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
                .resolveForUsage(voicePrefs, org.fcitx.fcitx5.android.echoime.ai.EchoModelUsage.VOICE_POLISH)
            val llmUrl = resolved?.baseUrl?.trim()?.ifEmpty { null } ?: voicePrefs.llmPrimaryUrl.getValue().trim()
            val llmBackup = resolved?.backupUrl?.trim() ?: voicePrefs.llmBackupUrl.getValue().trim()
            val llmKey = resolved?.apiKey ?: voicePrefs.llmApiKey.getValue()
            val llmModel = resolved?.model?.trim()?.ifEmpty { null } ?: voicePrefs.llmModel.getValue().trim()
            val llmTimeout = resolved?.timeoutSec ?: voicePrefs.llmTimeoutSec.getValue()
            if (llmUrl.isNotEmpty() && llmModel.isNotEmpty()) {
                // 先在输入框预上屏原始转写，降低等待润色时的空窗体感延迟
                updateComposingPreview(rawText)
                overlayUi.showProcessing(service.getString(R.string.echo_voice_polishing))
                val polishStartMs = SystemClock.elapsedRealtime()
                val effectivePolishPrompt = org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper
                    .buildVoicePolishSystemPrompt(voicePrefs.llmSystemPrompt.getValue(), userEnglish)
                val polished = runCancellableIo { onCancelReady ->
                    EchoLlmClient(
                        primaryUrl = llmUrl,
                        backupUrl = llmBackup,
                        apiKey = llmKey,
                        timeoutSec = llmTimeout
                    ).polishVoiceText(
                        rawText = rawText,
                        model = llmModel,
                        systemPrompt = effectivePolishPrompt,
                        onCancelReady = onCancelReady
                    )
                }
                currentCoroutineContext().ensureActive()
                val polishMs = (SystemClock.elapsedRealtime() - polishStartMs).coerceAtLeast(0L)
                polished.onSuccess {
                    if (it.isNotBlank()) {
                        finalText = it
                        voicePrefs.llmLastStatus.setValue("润色成功（${it.length} 字 · ${polishMs}ms）")
                    }
                }.onFailure { err ->
                    Timber.w(err, "EchoVoice LLM polish failed, falling back to raw ASR text")
                    voicePrefs.llmLastStatus.setValue("润色回退原句：${err.message ?: err.javaClass.simpleName}")
                }
            }
        }

        finalText = org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.postProcessVoiceText(
            text = finalText,
            userEnglish = userEnglish,
            autoSpaceCnEn = service.isAutoSpaceCnEnAllowedForCurrentEditor()
        )
        val pipelineJob = currentCoroutineContext()[Job]
        val runGen = voiceRunGen.get()
        currentCoroutineContext().ensureActive()
        overlayUi.hide()
        if (isPasswordEditor(service.currentInputEditorInfo) ||
            (expectedSession != null && currentEditorSessionKey() != expectedSession)
        ) {
            clearPreviewIfNeeded()
            return
        }
        hasVoiceComposing = false
        service.postFcitxJob {
            reset()
            service.lifecycleScope.launch(Dispatchers.Main) {
                if (pipelineJob?.isCancelled == true || voiceRunGen.get() != runGen) return@launch
                if (isPasswordEditor(service.currentInputEditorInfo)) return@launch
                if (expectedSession != null && currentEditorSessionKey() != expectedSession) return@launch
                service.commitText(finalText)
            }
        }
    }

    private fun showTransientHint(message: String) {
        autoHideJob?.cancel()
        overlayUi.showMessage(message)
        autoHideJob = service.lifecycleScope.launch(Dispatchers.Main) {
            delay(2200L)
            overlayUi.hide()
        }
    }

    fun release() {
        voiceRunGen.incrementAndGet()
        autoHideJob?.cancel()
        previewJob?.cancel()
        previewJob = null
        activeJob?.cancel()
        cancelActiveStreamSession()
        recorder.cancel()
        clearPreviewIfNeeded()
        overlayUi.hide()
    }

    companion object {
        private const val FIRST_PREVIEW_DELAY_MS = 600L
        private const val LIVE_PREVIEW_INTERVAL_MS = 1500L
        private const val OFFLINE_PREVIEW_INTERVAL_MS = 1000L
        private const val STREAM_CHUNK_BYTES = EchoAudioRecorder.SAMPLE_RATE * EchoAudioRecorder.BYTES_PER_SAMPLE * 160 / 1000 // 5120B (160ms)
        private const val FIRST_PREVIEW_MIN_BYTES = EchoAudioRecorder.SAMPLE_RATE * EchoAudioRecorder.BYTES_PER_SAMPLE * 4 / 10
        private const val LIVE_PREVIEW_MIN_NEW_BYTES = EchoAudioRecorder.SAMPLE_RATE * EchoAudioRecorder.BYTES_PER_SAMPLE * 6 / 10
    }
}
