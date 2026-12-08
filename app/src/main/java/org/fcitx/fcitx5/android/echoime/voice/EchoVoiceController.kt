/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.ui.EchoVoiceOverlayUi
import org.fcitx.fcitx5.android.echoime.ui.EchoVoicePermissionActivity
import org.fcitx.fcitx5.android.input.dependency.context
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.mechdancer.dependency.Dependent
import org.mechdancer.dependency.UniqueComponent
import org.mechdancer.dependency.manager.ManagedHandler
import org.mechdancer.dependency.manager.managedHandler
import timber.log.Timber

/**
 * 键盘内按住空格语音输入总控：
 * 权限检查 -> 启动 AudioRecord -> 实时波形浮层 -> 松开停止并调用可配置 ASR ->
 * 可选 LLM 润色（失败自动回退原始转写） -> 提交文字到当前输入框。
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
        inCancelZone = false
        hasVoiceComposing = false
        fcitxResetForVoice = false
        previewJob?.cancel()
        previewJob = null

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
        if (isOfflineMode) {
            if (EchoOfflineModelManager.resolveActiveAsrModel(service) == null) {
                showTransientHint(service.getString(R.string.echo_voice_need_offline_model))
                return
            }
        } else {
            val asrPrimary = voicePrefs.asrPrimaryUrl.getValue().trim()
            if (asrPrimary.isEmpty()) {
                showTransientHint(service.getString(R.string.echo_voice_need_config))
                return
            }
        }

        overlayUi.showRecording(0L, inCancelZone = false)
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
            }
        )
        startResult.onSuccess {
            if (voicePrefs.livePreviewEnabled.getValue()) {
                startLivePreviewLoop()
            }
        }.onFailure { err ->
            Timber.w(err, "EchoVoice start recording failed")
            showTransientHint(err.message ?: "启动录音失败")
        }
    }

    private fun startLivePreviewLoop() {
        previewJob?.cancel()
        previewJob = service.lifecycleScope.launch {
            var lastPcmBytes = 0
            val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
            val intervalMs = if (isOfflineMode) OFFLINE_PREVIEW_INTERVAL_MS else LIVE_PREVIEW_INTERVAL_MS
            while (recorder.isRecording()) {
                delay(intervalMs)
                if (!recorder.isRecording() || inCancelZone) {
                    continue
                }
                val snap = withContext(Dispatchers.IO) {
                    recorder.snapshotWav(minDurationMs = 900L)
                } ?: continue
                if (snap.pcmBytesCount - lastPcmBytes < LIVE_PREVIEW_MIN_NEW_BYTES) {
                    continue
                }
                lastPcmBytes = snap.pcmBytesCount
                val text = if (isOfflineMode) {
                    val active = EchoOfflineModelManager.resolveActiveAsrModel(service) ?: continue
                    EchoOfflineAsrClient.transcribePcm(service, active.first, active.second, snap.pcmBytes)
                        .getOrNull()?.trim().orEmpty()
                } else {
                    val previewTimeout = minOf(voicePrefs.asrTimeoutSec.getValue(), 8)
                    withContext(Dispatchers.IO) {
                        EchoAsrClient(
                            primaryUrl = voicePrefs.asrPrimaryUrl.getValue().trim(),
                            backupUrl = voicePrefs.asrBackupUrl.getValue().trim(),
                            apiKey = voicePrefs.asrApiKey.getValue(),
                            timeoutSec = previewTimeout
                        ).transcribeWav(
                            wavBytes = snap.wavBytes,
                            model = voicePrefs.asrModel.getValue(),
                            language = voicePrefs.asrLanguage.getValue(),
                            prompt = voicePrefs.asrPrompt.getValue()
                        )
                    }.getOrNull()?.text?.trim().orEmpty()
                }
                if (text.isNotEmpty() && recorder.isRecording() && !inCancelZone) {
                    if (!fcitxResetForVoice) {
                        fcitxResetForVoice = true
                        service.postFcitxJob { reset() }
                    }
                    overlayUi.updateLivePreview(text)
                    service.setVoiceComposingPreview(text)
                    hasVoiceComposing = true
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
            clearPreviewIfNeeded()
            return
        }
        if (cancel) {
            recorder.cancel()
            clearPreviewIfNeeded()
            overlayUi.hide()
            return
        }

        overlayUi.showProcessing(service.getString(R.string.echo_voice_transcribing))
        activeJob = service.lifecycleScope.launch {
            val stopResult = withContext(Dispatchers.IO) {
                recorder.stopAndEncodeWav()
            }
            when (stopResult) {
                EchoAudioRecorder.StopResult.Empty -> {
                    clearPreviewIfNeeded()
                    overlayUi.hide()
                    return@launch
                }
                EchoAudioRecorder.StopResult.TooShort -> {
                    clearPreviewIfNeeded()
                    showTransientHint(service.getString(R.string.echo_voice_too_short))
                    return@launch
                }
                is EchoAudioRecorder.StopResult.Ready -> {
                    runTranscriptionPipeline(stopResult)
                }
            }
        }
    }

    private suspend fun runTranscriptionPipeline(stopResult: EchoAudioRecorder.StopResult.Ready) {
        val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
        val rawText: String
        if (isOfflineMode) {
            val active = EchoOfflineModelManager.resolveActiveAsrModel(service)
            if (active == null) {
                clearPreviewIfNeeded()
                showTransientHint(service.getString(R.string.echo_voice_need_offline_model))
                return
            }
            val offlineResult = EchoOfflineAsrClient.transcribePcm(
                context = service,
                modelSpec = active.first,
                files = active.second,
                pcmBytes = stopResult.pcmBytes
            )
            rawText = offlineResult.getOrElse { err ->
                Timber.w(err, "EchoVoice offline ASR failed")
                clearPreviewIfNeeded()
                voicePrefs.asrLastStatus.setValue("离线转写失败：${err.message ?: err.javaClass.simpleName}")
                showTransientHint(err.message ?: "离线语音转写失败")
                return
            }.trim()
            if (rawText.isEmpty()) {
                clearPreviewIfNeeded()
                showTransientHint(service.getString(R.string.echo_voice_empty_result))
                return
            }
            voicePrefs.asrLastStatus.setValue("上次离线转写成功（${active.first.displayName}，${rawText.length} 字）")
        } else {
            val primaryUrl = voicePrefs.asrPrimaryUrl.getValue().trim()
            val backupUrl = voicePrefs.asrBackupUrl.getValue().trim()
            val apiKey = voicePrefs.asrApiKey.getValue()
            val model = voicePrefs.asrModel.getValue()
            val language = voicePrefs.asrLanguage.getValue()
            val prompt = voicePrefs.asrPrompt.getValue()
            val timeoutSec = voicePrefs.asrTimeoutSec.getValue()

            val asrResult = withContext(Dispatchers.IO) {
                EchoAsrClient(
                    primaryUrl = primaryUrl,
                    backupUrl = backupUrl,
                    apiKey = apiKey,
                    timeoutSec = timeoutSec
                ).transcribeWav(
                    wavBytes = stopResult.wavBytes,
                    model = model,
                    language = language,
                    prompt = prompt
                )
            }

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
            voicePrefs.asrLastStatus.setValue("上次转写成功（${rawText.length} 字）")
        }

        var finalText = rawText
        if (voicePrefs.llmPostProcessEnabled.getValue()) {
            val llmUrl = voicePrefs.llmPrimaryUrl.getValue().trim()
            val llmModel = voicePrefs.llmModel.getValue().trim()
            if (llmUrl.isNotEmpty() && llmModel.isNotEmpty()) {
                overlayUi.showProcessing(service.getString(R.string.echo_voice_polishing))
                val polished = withContext(Dispatchers.IO) {
                    EchoLlmClient(
                        primaryUrl = llmUrl,
                        backupUrl = voicePrefs.llmBackupUrl.getValue().trim(),
                        apiKey = voicePrefs.llmApiKey.getValue(),
                        timeoutSec = voicePrefs.llmTimeoutSec.getValue()
                    ).polishVoiceText(
                        rawText = rawText,
                        model = llmModel,
                        systemPrompt = voicePrefs.llmSystemPrompt.getValue()
                    )
                }
                polished.onSuccess {
                    if (it.isNotBlank()) {
                        finalText = it
                        voicePrefs.llmLastStatus.setValue("润色成功（${it.length} 字）")
                    }
                }.onFailure { err ->
                    Timber.w(err, "EchoVoice LLM polish failed, falling back to raw ASR text")
                    voicePrefs.llmLastStatus.setValue("润色回退原句：${err.message ?: err.javaClass.simpleName}")
                }
            }
        }

        overlayUi.hide()
        hasVoiceComposing = false
        service.postFcitxJob {
            reset()
            service.lifecycleScope.launch(Dispatchers.Main) {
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
        autoHideJob?.cancel()
        previewJob?.cancel()
        previewJob = null
        activeJob?.cancel()
        recorder.cancel()
        clearPreviewIfNeeded()
        overlayUi.hide()
    }

    companion object {
        private const val LIVE_PREVIEW_INTERVAL_MS = 1800L
        private const val OFFLINE_PREVIEW_INTERVAL_MS = 1200L
        private const val LIVE_PREVIEW_MIN_NEW_BYTES = EchoAudioRecorder.SAMPLE_RATE * EchoAudioRecorder.BYTES_PER_SAMPLE * 6 / 10
    }
}
