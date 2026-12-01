package com.ccpanes.chat

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer

/**
 * 系统语音识别：Android `SpeechRecognizer`（zh-CN，优先离线模型）。全部在主线程调用，回调也在主线程。
 *
 * 与 iOS `SFSpeechRecognizer` 的差别：没有单独的「语音识别」授权，只需要麦克风权限；
 * 系统判定说完（静音）会自己结束并给出最终结果。
 *
 * @param requestMicrophonePermission 弹系统的麦克风授权框并返回结果（由界面用 Activity Result API 提供）；
 *   为 null 时未授权直接按「被拒」处理。
 */
class SystemSpeechBackend(
    context: Context,
    private val requestMicrophonePermission: (suspend () -> Boolean)? = null,
) : SpeechBackend {
    private val context = context.applicationContext
    private var recognizer: SpeechRecognizer? = null

    override suspend fun authorize(): SpeechAuthorization {
        if (!SpeechRecognizer.isRecognitionAvailable(context)) return SpeechAuthorization.Unavailable
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            return SpeechAuthorization.Granted
        }
        val granted = requestMicrophonePermission?.invoke() ?: false
        return if (granted) SpeechAuthorization.Granted else SpeechAuthorization.MicDenied
    }

    override fun start(onEvent: (SpeechEvent) -> Unit) {
        cancel()
        if (!SpeechRecognizer.isRecognitionAvailable(context)) throw SpeechBackendError.RecognizerUnavailable()
        val recognizer = SpeechRecognizer.createSpeechRecognizer(context) ?: throw SpeechBackendError.RecognizerUnavailable()
        recognizer.setRecognitionListener(Listener(onEvent))
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, "zh-CN")
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
            .putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
        this.recognizer = recognizer
        recognizer.startListening(intent)
    }

    override fun finish() {
        recognizer?.stopListening()
    }

    override fun cancel() {
        val current = recognizer ?: return
        recognizer = null
        current.cancel()
        current.destroy()
    }

    private class Listener(private val emit: (SpeechEvent) -> Unit) : RecognitionListener {
        private fun text(results: Bundle?): String =
            results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty()

        override fun onPartialResults(partialResults: Bundle?) {
            val text = text(partialResults)
            if (text.isNotEmpty()) emit(SpeechEvent.Partial(text))
        }

        override fun onResults(results: Bundle?) = emit(SpeechEvent.Final(text(results)))

        override fun onError(error: Int) = emit(SpeechRecognizerErrors.event(error))

        override fun onReadyForSpeech(params: Bundle?) = Unit
        override fun onBeginningOfSpeech() = Unit
        override fun onRmsChanged(rmsdB: Float) = Unit
        override fun onBufferReceived(buffer: ByteArray?) = Unit
        override fun onEndOfSpeech() = Unit
        override fun onEvent(eventType: Int, params: Bundle?) = Unit
    }
}
