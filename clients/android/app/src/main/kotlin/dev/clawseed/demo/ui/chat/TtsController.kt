package dev.clawseed.demo.ui.chat

import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaPlayer
import android.os.SystemClock
import android.provider.Settings
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.util.Log
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.client.GatewayApiException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.Locale
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

enum class SpeechBackend { SYSTEM, MIMO }

data class TtsEngineInfo(
    val packageName: String,
    val displayName: String,
    val isSystemDefault: Boolean,
)

enum class TtsTestStatus { IDLE, TESTING, SUCCESS, FAILURE }

data class MiMoVoiceOption(
    val id: String,
    val displayName: String,
    val description: String,
)

enum class MiMoTtsTestStatus { IDLE, TESTING, SUCCESS, FAILURE }

data class MiMoTtsTestState(
    val voiceId: String? = null,
    val status: MiMoTtsTestStatus = MiMoTtsTestStatus.IDLE,
    val errorMessage: String? = null,
)

/** Preset voices supported by the MiMo V2.5 TTS model. */
val MIMO_VOICE_OPTIONS = listOf(
    MiMoVoiceOption("冰糖", "冰糖", "中文 · 活泼少女"),
    MiMoVoiceOption("茉莉", "茉莉", "中文 · 知性女声"),
    MiMoVoiceOption("苏打", "苏打", "中文 · 阳光少年"),
    MiMoVoiceOption("白桦", "白桦", "中文 · 成熟男声"),
    MiMoVoiceOption("Mia", "Mia", "English · Lively girl"),
    MiMoVoiceOption("Chloe", "Chloe", "English · Sweet dreamy"),
    MiMoVoiceOption("Milo", "Milo", "English · Sunny boy"),
    MiMoVoiceOption("Dean", "Dean", "English · Steady gentle"),
)

data class TtsTestState(
    val packageName: String? = null,
    val status: TtsTestStatus = TtsTestStatus.IDLE,
    val errorMessage: String? = null,
)

/**
 * Thin wrapper around Android's [TextToSpeech] and the MiMo cloud TTS endpoint for speaking
 * assistant replies aloud.
 *
 * Mirrors the speech-output behavior of Kai (which uses the KMP `nl.marc_apps.tts` library) but
 * uses the platform TTS directly — ClawSeed's Android client is a pure-Android app, so no extra
 * dependency is needed. Exposes [isSpeaking] and [speakingMessageId] so the UI can reflect
 * playback state (per-message stop button, top-bar stop affordance) without polling.
 *
 * Engine binding strategy: the 2-arg `TextToSpeech(context, listener)` constructor relies on the
 * system's default-engine resolution, which on some OEM ROMs (HyperOS/MIUI) returns no default
 * even when engines are installed — `onInit` then reports ERROR and no audio ever plays. To match
 * Kai (which explicitly binds to an engine package), we first try the default engine; on FAILURE
 * we enumerate every installed package that handles the TTS service intent and bind to each
 * explicitly (3-arg constructor) until one inits successfully. Degrades gracefully to a no-op if
 * no engine can be loaded.
 *
 * Streaming playback: [beginStream] starts an utterance that accepts chunks as they arrive
 * (see [SpeechStream]). The system engine appends each chunk with `QUEUE_ADD`; the MiMo backend
 * synthesizes ahead of playback and writes every segment's PCM into one [AudioTrack], so
 * consecutive sentences play back-to-back instead of waiting for a fresh player per segment.
 */
class TtsController(context: Context) {

    /**
     * One streaming utterance. Append speakable chunks as the reply is generated, then call
     * [finish] once no more text will arrive (or [cancel] to stop it early). Stale handles
     * (cancelled, or superseded by a newer stream) are ignored.
     */
    class SpeechStream internal constructor(
        private val controller: TtsController,
        private val token: Long,
        initialMessageId: String,
    ) {
        private var messageId: String = initialMessageId
        private var closed = false

        /** Speak [chunk]. It should already be speakable text (Markdown stripped). */
        fun append(chunk: String) {
            if (!closed) controller.appendStreamChunk(token, messageId, chunk)
        }

        /**
         * Re-point playback state at the finalized message once the authoritative reply lands,
         * so the per-message stop button follows the finished bubble.
         */
        fun rename(newMessageId: String) {
            if (closed || messageId == newMessageId) return
            messageId = newMessageId
            controller.renameStreamMessage(token, newMessageId)
        }

        /** No more chunks will be appended; let queued/playing audio finish. */
        fun finish() {
            if (closed) return
            closed = true
            controller.finishStream(token)
        }

        /** Drop everything that has not played yet. */
        fun cancel() {
            if (closed) return
            closed = true
            controller.cancelStream(token)
        }
    }

    private val appContext = context.applicationContext
    private val cloudPlayer = MiMoTtsPlayer(
        onPlaybackStart = { onCloudPlaybackStart() },
        onPlaybackEnd = { onCloudPlaybackEnd() },
        onFallback = { text -> speakWithSystemFallback(text) },
    )

    @Volatile private var backend = SpeechBackend.SYSTEM
    @Volatile private var mimoModel = "mimo-v2.5-tts"
    @Volatile private var mimoVoice = "Chloe"
    @Volatile private var mimoInstructions = ""

    private val _isSpeaking = MutableStateFlow(false)
    val isSpeaking: StateFlow<Boolean> = _isSpeaking.asStateFlow()

    private val _speakingMessageId = MutableStateFlow<String?>(null)
    val speakingMessageId: StateFlow<String?> = _speakingMessageId.asStateFlow()

    private val _activeEnginePackage = MutableStateFlow<String?>(null)
    val activeEnginePackage: StateFlow<String?> = _activeEnginePackage.asStateFlow()

    /** True once an engine reported SUCCESS in the init callback. */
    @Volatile private var engineReady = false

    /** Currently bound engine instance (null until the first successful init, or during a retry). */
    private var tts: TextToSpeech? = null

    /** Engine packages already attempted, to avoid retrying. `null` = the default-engine attempt. */
    private val triedEngines = mutableSetOf<String?>()

    /**
     * Set if `onInit` fires synchronously during the `TextToSpeech` constructor, before [tts] is
     * assigned. The constructor call site replays the deferred status once the field is set.
     */
    private var pendingInitStatus: Int? = null

    // ── Streaming speech state ──
    private var nextStreamToken = 0L
    @Volatile private var activeStreamToken: Long? = null
    @Volatile private var streamMessageId: String? = null
    @Volatile private var streamBackend: SpeechBackend? = null
    private var systemStreamStarted = false
    @Volatile private var systemUtteranceSeq = 0
    /** Utterance id of the last chunk handed to the system engine; its completion ends playback. */
    @Volatile private var systemLastUtteranceId: String? = null
    /** Message id currently associated with MiMo playback (manual or streaming). */
    @Volatile private var cloudMessageId: String? = null

    init {
        startInit(enginePackage = null)
    }

    fun setBackend(value: SpeechBackend) {
        if (backend == value) return
        backend = value
        if (value == SpeechBackend.SYSTEM) {
            cloudPlayer.stop()
            if (cloudMessageId != null) {
                cloudMessageId = null
                _isSpeaking.value = false
                _speakingMessageId.value = null
            }
        }
    }

    fun setMiMoSettings(model: String, voice: String, instructions: String) {
        mimoModel = model.ifBlank { "mimo-v2.5-tts" }
        mimoVoice = voice.ifBlank { "Chloe" }
        mimoInstructions = instructions
    }

    // =========================================================================================
    // Streaming speech API
    // =========================================================================================

    /**
     * Start speaking an assistant reply while it is still being generated. Interrupts any
     * playback in progress. The returned handle must be [SpeechStream.finish]ed by the caller.
     */
    fun beginStream(messageId: String): SpeechStream {
        stop()
        val token = ++nextStreamToken
        activeStreamToken = token
        streamMessageId = messageId
        streamBackend = backend
        systemStreamStarted = false
        systemUtteranceSeq = 0
        Log.i(TAG, "beginStream id=$messageId backend=$backend")
        if (backend == SpeechBackend.MIMO) {
            cloudMessageId = messageId
            cloudPlayer.beginStream(mimoModel, mimoVoice, mimoInstructions)
        }
        return SpeechStream(this, token, messageId)
    }

    private fun appendStreamChunk(token: Long, messageId: String, text: String) {
        if (token != activeStreamToken || text.isBlank()) return
        when (streamBackend) {
            SpeechBackend.MIMO -> cloudPlayer.append(text)
            else -> {
                val id = streamMessageId ?: messageId
                speakWithSystemStreaming(text, id)
            }
        }
    }

    private fun renameStreamMessage(token: Long, messageId: String) {
        if (token != activeStreamToken) return
        val previous = streamMessageId
        streamMessageId = messageId
        if (streamBackend == SpeechBackend.MIMO) {
            cloudMessageId = messageId
        }
        if (previous != null && _speakingMessageId.value == previous) {
            _speakingMessageId.value = messageId
        }
    }

    private fun finishStream(token: Long) {
        if (token != activeStreamToken) return
        val backendWasMiMo = streamBackend == SpeechBackend.MIMO
        Log.i(TAG, "finishStream id=$streamMessageId backend=$streamBackend")
        clearStreamState()
        // The player keeps playing its prefetched tail; only the text input ends here.
        if (backendWasMiMo) cloudPlayer.finishStream()
    }

    private fun cancelStream(token: Long) {
        if (token != activeStreamToken) return
        stop()
    }

    private fun clearStreamState() {
        activeStreamToken = null
        streamMessageId = null
        streamBackend = null
        systemStreamStarted = false
    }

    // =========================================================================================
    // One-shot speech API
    // =========================================================================================

    /**
     * Speak [text] in full, replacing any current utterance. [messageId] is used to tie playback
     * state back to a specific chat entry.
     */
    fun speak(text: String, messageId: String) {
        stop()
        if (text.isBlank()) return
        if (backend == SpeechBackend.MIMO) {
            cloudMessageId = messageId
            cloudPlayer.speak(text, mimoModel, mimoVoice, mimoInstructions)
            return
        }
        speakWithSystem(text, messageId)
    }

    private fun speakWithSystem(text: String, messageId: String) {
        val engine = tts
        if (text.isBlank()) return
        if (!engineReady || engine == null) {
            Log.w(TAG, "speak ignored: engine not ready")
            return
        }
        Log.i(TAG, "speak id=$messageId len=${text.length}")
        systemLastUtteranceId = messageId
        _speakingMessageId.value = messageId
        _isSpeaking.value = true
        // QUEUE_FLUSH drops anything in progress so a new reply interrupts the previous one.
        val result = engine.speak(text, TextToSpeech.QUEUE_FLUSH, null, messageId)
        if (result == TextToSpeech.ERROR) {
            systemLastUtteranceId = null
            _isSpeaking.value = false
            _speakingMessageId.value = null
        }
    }

    /** Enqueue one streamed chunk on the system engine, keeping playback gapless. */
    private fun speakWithSystemStreaming(text: String, messageId: String) {
        val engine = tts
        if (!engineReady || engine == null) return
        val flush = !systemStreamStarted
        systemStreamStarted = true
        val utteranceId = "$messageId#s${systemUtteranceSeq++}"
        systemLastUtteranceId = utteranceId
        _speakingMessageId.value = messageId
        _isSpeaking.value = true
        val queueMode = if (flush) TextToSpeech.QUEUE_FLUSH else TextToSpeech.QUEUE_ADD
        val result = engine.speak(text, queueMode, null, utteranceId)
        if (result == TextToSpeech.ERROR && flush) {
            systemLastUtteranceId = null
            _isSpeaking.value = false
            _speakingMessageId.value = null
        }
    }

    /**
     * MiMo synthesis failed for a segment: keep the reply audible through the system engine
     * instead of going silent. Chunks queue up so nothing already playing is cut off.
     */
    private fun speakWithSystemFallback(text: String) {
        if (text.isBlank()) return
        val messageId = cloudMessageId ?: streamMessageId ?: return
        val engine = tts
        if (!engineReady || engine == null) {
            Log.w(TAG, "MiMo fallback skipped: system engine not ready")
            onCloudPlaybackEnd()
            return
        }
        val utteranceId = "$messageId#f${systemUtteranceSeq++}"
        systemLastUtteranceId = utteranceId
        _speakingMessageId.value = messageId
        _isSpeaking.value = true
        val result = engine.speak(text, TextToSpeech.QUEUE_ADD, null, utteranceId)
        if (result == TextToSpeech.ERROR) {
            systemLastUtteranceId = null
            _isSpeaking.value = false
            _speakingMessageId.value = null
        }
    }

    private fun onCloudPlaybackStart() {
        Log.i(TAG, "cloud playback start id=${cloudMessageId ?: streamMessageId}")
        _speakingMessageId.value = cloudMessageId ?: streamMessageId
        _isSpeaking.value = true
    }

    private fun onCloudPlaybackEnd() {
        Log.i(TAG, "cloud playback end id=$cloudMessageId")
        cloudMessageId = null
        _isSpeaking.value = false
        _speakingMessageId.value = null
    }

    /** Stop any in-progress speech and clear playback state. */
    fun stop() {
        activeStreamToken = null
        streamMessageId = null
        streamBackend = null
        systemStreamStarted = false
        systemLastUtteranceId = null
        cloudMessageId = null
        cloudPlayer.stop()
        tts?.stop()
        _isSpeaking.value = false
        _speakingMessageId.value = null
    }

    /** Release the engine. Call from [androidx.lifecycle.ViewModel.onCleared]. */
    fun shutdown() {
        cloudPlayer.shutdown()
        tts?.let {
            it.stop()
            it.shutdown()
        }
        engineReady = false
        _isSpeaking.value = false
        _speakingMessageId.value = null
        _activeEnginePackage.value = null
    }

    // =========================================================================================
    // Engine lifecycle
    // =========================================================================================

    /** Returns installed TTS engine packages, common high-quality engines ordered first. */
    private fun queryEngines(): List<String> {
        return orderedEnginePackages(appContext)
    }

    private fun startInit(enginePackage: String?) {
        pendingInitStatus = null
        val listener = TextToSpeech.OnInitListener { status ->
            val engine = tts
            if (engine != null) {
                handleInit(engine, status, enginePackage)
            } else {
                // Synchronous init during the constructor — defer until the field is assigned.
                pendingInitStatus = status
            }
        }
        val instance = if (enginePackage == null) {
            TextToSpeech(appContext, listener)
        } else {
            TextToSpeech(appContext, listener, enginePackage)
        }
        tts = instance
        // Replay a deferred synchronous init now that the field is set.
        pendingInitStatus?.let { status ->
            pendingInitStatus = null
            handleInit(instance, status, enginePackage)
        }
    }

    private fun handleInit(engine: TextToSpeech, status: Int, enginePackage: String?) {
        if (status == TextToSpeech.SUCCESS) {
            configureEngine(engine, enginePackage)
            return
        }
        // This engine failed — release it and try the next candidate explicitly.
        Log.w(TAG, "init ERROR for engine=$enginePackage; trying alternatives")
        engine.shutdown()
        if (tts === engine) tts = null
        triedEngines.add(enginePackage)

        val next = queryEngines().firstOrNull { it !in triedEngines }
        if (next != null) {
            startInit(next)
        } else {
            engineReady = false
            Log.w(TAG, "no TTS engine could be initialized; tried=$triedEngines")
        }
    }

    private fun configureEngine(engine: TextToSpeech, enginePackage: String?) {
        Log.i(TAG, "init SUCCESS engine=$enginePackage defaultEngine=${engine.defaultEngine}")
        engineReady = true
        _activeEnginePackage.value = enginePackage ?: engine.defaultEngine

        // Try the system locale; if its voice data is missing, fall back to English so we still
        // produce *some* audio rather than going silent. We keep engineReady=true regardless so
        // speak() is attempted — the engine itself decides whether it can render the text.
        var langResult = engine.setLanguage(Locale.getDefault())
        Log.i(TAG, "setLanguage(${Locale.getDefault()})=$langResult")
        if (langResult == TextToSpeech.LANG_MISSING_DATA ||
            langResult == TextToSpeech.LANG_NOT_SUPPORTED
        ) {
            langResult = engine.setLanguage(Locale.ENGLISH)
            Log.i(TAG, "fallback setLanguage(ENGLISH)=$langResult")
        }

        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) {
                Log.i(TAG, "onStart id=$utteranceId")
                // Playback state is set when a chunk is enqueued so a queued reply shows as
                // speaking immediately; keep the message id already published.
                _isSpeaking.value = true
            }

            override fun onDone(utteranceId: String?) {
                Log.i(TAG, "onDone id=$utteranceId")
                if (utteranceId == null || utteranceId == systemLastUtteranceId) {
                    systemLastUtteranceId = null
                    _isSpeaking.value = false
                    _speakingMessageId.value = null
                }
            }

            @Deprecated("Required override", ReplaceWith(""))
            override fun onError(utteranceId: String?) {
                Log.w(TAG, "onError id=$utteranceId")
                onUtteranceFailed(utteranceId)
            }

            override fun onError(utteranceId: String?, errorCode: Int) {
                Log.w(TAG, "onError id=$utteranceId code=$errorCode")
                onUtteranceFailed(utteranceId)
            }
        })

        // Log available voices for diagnostics (engine-dependent).
        val voices = engine.voices
        if (voices.isNullOrEmpty()) {
            Log.i(TAG, "no voices reported by engine")
        } else {
            Log.i(TAG, "voices: " + voices.joinToString(", ") {
                "${it.name}[${it.locale?.toLanguageTag()}]"
            })
        }
    }

    private fun onUtteranceFailed(utteranceId: String?) {
        if (utteranceId == null || utteranceId == systemLastUtteranceId) {
            systemLastUtteranceId = null
            _isSpeaking.value = false
            _speakingMessageId.value = null
        }
    }

    companion object {
        /** Lists installed TTS engines in the same preference order used by runtime playback. */
        fun installedEngines(context: Context): List<TtsEngineInfo> {
            val packages = orderedEnginePackages(context.applicationContext)
            val defaultPackage = Settings.Secure.getString(
                context.contentResolver,
                Settings.Secure.TTS_DEFAULT_SYNTH,
            )
            val pm = context.packageManager
            return packages.map { packageName ->
                val displayName = runCatching {
                    pm.getApplicationLabel(pm.getApplicationInfo(packageName, 0)).toString()
                }.getOrDefault(packageName)
                TtsEngineInfo(
                    packageName = packageName,
                    displayName = displayName,
                    isSystemDefault = packageName == defaultPackage,
                )
            }
        }

        private fun orderedEnginePackages(context: Context): List<String> {
            val pm = context.packageManager
            val intent = Intent(TextToSpeech.Engine.INTENT_ACTION_TTS_SERVICE)
            @Suppress("DEPRECATION")
            val resolved = pm.queryIntentServices(intent, 0)
            val packages = resolved.mapNotNull { it.serviceInfo?.packageName }.distinct()
            return (PREFERRED_ENGINES.filter { it in packages } + packages).distinct()
        }

        private val PREFERRED_ENGINES = listOf(
            "com.google.android.tts",
            "com.xiaomi.mibrain.speech",
            "com.iflytek.speechcloud",
            "com.baidu.duersdk.actionsdk",
            "com.samsung.SMT",
            "com.huawei.himovie.tts",
        )
        private const val TAG = "ClawSeedTts"
    }
}

internal const val MAX_TTS_SYNTHESIS_ATTEMPTS = 3
internal const val INITIAL_TTS_RETRY_DELAY_MS = 400L

/** Wraps a corrupt WAV response so segment retry treats it as a transient synthesis failure. */
internal class InvalidTtsAudioException(cause: Throwable) :
    Exception("MiMo TTS returned invalid audio", cause)

internal fun isRetryableTtsError(error: Throwable): Boolean = when (error) {
    is GatewayApiException -> error.httpCode == 408 || error.httpCode == 429 || error.httpCode >= 500
    is IllegalArgumentException, is CancellationException -> false
    else -> true
}

/** Retries a transient TTS failure with exponential backoff before giving up. */
internal suspend fun <T> retryTtsAttempts(
    maxAttempts: Int,
    initialDelayMs: Long,
    isRetryable: (Throwable) -> Boolean,
    onRetry: (attempt: Int, error: Throwable, delayMs: Long) -> Unit = { _, _, _ -> },
    block: suspend () -> Result<T>,
): Result<T> {
    var lastError: Throwable? = null
    var delayMs = initialDelayMs
    for (attempt in 1..maxAttempts) {
        currentCoroutineContext().ensureActive()
        val result = block()
        if (result.isSuccess) return result
        val error = result.exceptionOrNull() ?: IllegalStateException("TTS attempt failed")
        lastError = error
        if (!isRetryable(error)) return result
        if (attempt < maxAttempts) {
            onRetry(attempt, error, delayMs)
            delay(delayMs)
            delayMs *= 2
        }
    }
    return Result.failure(lastError ?: IllegalStateException("TTS failed"))
}

/**
 * MiMo cloud player. Requests short WAV segments through the gateway and streams their PCM into a
 * single [AudioTrack], prefetching upcoming segments so consecutive sentences play back-to-back
 * instead of waiting for a fresh `MediaPlayer` to start after every request.
 */
private class MiMoTtsPlayer(
    private val onPlaybackStart: () -> Unit,
    private val onPlaybackEnd: () -> Unit,
    private val onFallback: (String) -> Unit,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile private var job: Job? = null
    @Volatile private var chunks: Channel<String>? = null

    /** Start accepting chunks; audio is synthesized and played as they arrive. */
    fun beginStream(model: String, voice: String, instructions: String) {
        stop()
        val channel = Channel<String>(Channel.UNLIMITED)
        chunks = channel
        job = scope.launch { runPipeline(channel, model, voice, instructions) }
    }

    fun append(text: String) {
        chunks?.trySend(text)
    }

    fun finishStream() {
        chunks?.close()
    }

    /** Synthesize and play [text] in one go, splitting it at sentence boundaries. */
    fun speak(text: String, model: String, voice: String, instructions: String) {
        beginStream(model, voice, instructions)
        speechChunks(text).forEach(::append)
        finishStream()
    }

    fun stop() {
        job?.cancel()
        job = null
        chunks?.close()
        chunks = null
    }

    fun shutdown() {
        stop()
        scope.coroutineContext.cancel()
    }

    private suspend fun runPipeline(
        channel: Channel<String>,
        model: String,
        voice: String,
        instructions: String,
    ) {
        val writeQueue = Channel<WavPcm>(AUDIO_QUEUE_CAPACITY)
        val segments = Channel<Segment>(Channel.UNLIMITED)
        val synthesisSlots = Semaphore(PREFETCH_COUNT)
        var usingFallback = false
        var audioStarted = false
        var audioFormat: Pair<Int, Int>? = null
        try {
            coroutineScope {
                // Writing to the streaming AudioTrack blocks for as long as the segment
                // plays, so it runs in its own coroutine: the scheduling loop below stays
                // free to keep prefetching and synthesizing the upcoming sentences.
                val writer = launch {
                    val sink = PcmSink()
                    try {
                        for (wav in writeQueue) sink.write(wav)
                        sink.drain()
                    } finally {
                        sink.release()
                    }
                }

                // Pulls speakable chunks as they stream in and starts synthesis immediately,
                // up to PREFETCH_COUNT requests in flight, independent of playback progress.
                val producer = launch {
                    while (true) {
                        synthesisSlots.acquire()
                        val text = channel.receiveCatching().getOrNull()
                        if (text == null) break
                        segments.send(
                            Segment(text, async { synthesizeSegment(text, model, voice, instructions) }),
                        )
                    }
                    segments.close()
                }

                suspend fun enterFallback(firstText: String) {
                    usingFallback = true
                    producer.cancel()
                    // Let already-queued audio play out before the system engine takes over,
                    // otherwise both players would talk over each other.
                    writeQueue.close()
                    writer.join()
                    onFallback(firstText)
                    while (true) {
                        val pending = segments.tryReceive().getOrNull() ?: break
                        pending.audio.cancel()
                        onFallback(pending.text)
                    }
                }

                while (true) {
                    if (usingFallback) {
                        val text = channel.receiveCatching().getOrNull() ?: break
                        onFallback(text)
                        continue
                    }
                    val segment = segments.receiveCatching().getOrNull() ?: break
                    val wavResult = try {
                        segment.audio.await()
                    } finally {
                        synthesisSlots.release()
                    }
                    if (wavResult.isFailure) {
                        Log.w(TAG, "MiMo TTS segment failed", wavResult.exceptionOrNull())
                        enterFallback(segment.text)
                        continue
                    }
                    val audio = wavResult.getOrThrow()
                    val format = audio.sampleRate to audio.channelCount
                    if (audioFormat == null) {
                        audioFormat = format
                    } else if (audioFormat != format) {
                        Log.w(TAG, "MiMo TTS segment format changed: $audioFormat -> $format")
                        enterFallback(segment.text)
                        continue
                    }
                    if (!audioStarted) {
                        audioStarted = true
                        onPlaybackStart()
                    }
                    writeQueue.send(audio)
                }
                if (!usingFallback) {
                    writeQueue.close()
                    writer.join()
                    if (audioStarted) onPlaybackEnd()
                }
            }
        } catch (cancelled: CancellationException) {
            // stop() owns playback state for a cancelled stream.
            throw cancelled
        } catch (error: Exception) {
            Log.w(TAG, "MiMo TTS pipeline failed", error)
            if (audioStarted && !usingFallback) onPlaybackEnd()
        }
    }

    private suspend fun synthesize(
        text: String,
        model: String,
        voice: String,
        instructions: String,
    ): Result<ByteArray> {
        if (!ClawSeedAndroid.isInitialized) {
            return Result.failure(IllegalStateException("Gateway is not ready"))
        }
        return ClawSeedAndroid.gatewayClient().synthesizeTts(
            text = text,
            model = model,
            voice = voice,
            instructions = instructions,
        )
    }

    private suspend fun synthesizeSegment(
        text: String,
        model: String,
        voice: String,
        instructions: String,
    ): Result<WavPcm> {
        return retryTtsAttempts(
            maxAttempts = MAX_TTS_SYNTHESIS_ATTEMPTS,
            initialDelayMs = INITIAL_TTS_RETRY_DELAY_MS,
            isRetryable = ::isRetryableTtsError,
            onRetry = { attempt, error, delayMs ->
                Log.w(
                    TAG,
                    "MiMo TTS attempt $attempt/$MAX_TTS_SYNTHESIS_ATTEMPTS failed; retrying in ${delayMs}ms",
                    error,
                )
            },
        ) {
            val raw = synthesize(text, model, voice, instructions)
            val bytes = raw.getOrNull()
            if (bytes == null) {
                Result.failure(raw.exceptionOrNull() ?: IllegalStateException("MiMo TTS failed"))
            } else {
                try {
                    Result.success(WavPcm.parse(bytes))
                } catch (error: Exception) {
                    Result.failure(InvalidTtsAudioException(error))
                }
            }
        }
    }

    private fun speechChunks(text: String): List<String> {
        val normalized = text.replace(Regex("\\s+"), " ").trim()
        if (normalized.length <= MAX_SEGMENT_CHARS) return listOf(normalized)
        val chunks = mutableListOf<String>()
        var current = StringBuilder()
        for (sentence in normalized.split(Regex("(?<=[。！？；.!?;])\\s*"))) {
            if (sentence.isBlank()) continue
            if (current.length + sentence.length > MAX_SEGMENT_CHARS && current.isNotEmpty()) {
                chunks += current.toString().trim()
                current = StringBuilder()
            }
            current.append(sentence)
        }
        if (current.isNotEmpty()) chunks += current.toString().trim()
        return chunks.ifEmpty { listOf(normalized.take(8_000)) }
    }

    private class Segment(val text: String, val audio: kotlinx.coroutines.Deferred<Result<WavPcm>>)

    private companion object {
        const val TAG = "ClawSeedMiMoTts"
        /** Up to this many segments are synthesized ahead of the one being played. */
        const val PREFETCH_COUNT = 2
        /** Synthesized segments buffered ahead of the writer (bounds memory, not latency). */
        const val AUDIO_QUEUE_CAPACITY = 2
        /** Upper bound for one synthesis request; streaming already sends shorter chunks. */
        const val MAX_SEGMENT_CHARS = 180
    }
}


/**
 * Writes consecutive PCM16 WAV segments into one [AudioTrack]. Keeping a single streaming
 * track for the whole reply is what removes the audible pause between sentences.
 */
private class PcmSink {
    private var track: AudioTrack? = null
    private var sampleRate = 0
    private var channelCount = 0
    private var framesWritten = 0L

    /** Append the parsed segment's PCM payload to the running stream. */
    suspend fun write(wav: WavPcm) {
        val current = track
        if (current == null) {
            sampleRate = wav.sampleRate
            channelCount = wav.channelCount
            val created = createTrack(wav.sampleRate, wav.channelCount)
            created.play()
            track = created
        } else if (wav.sampleRate != sampleRate || wav.channelCount != channelCount) {
            throw IllegalStateException("MiMo TTS segment format changed")
        }
        val target = track ?: throw IllegalStateException("AudioTrack unavailable")
        var offset = 0
        while (offset < wav.pcm.size) {
            // Writing blocks while the buffer is full; check cancellation between small
            // chunks so stop() silences the track promptly.
            currentCoroutineContext().ensureActive()
            val size = minOf(WRITE_CHUNK_BYTES, wav.pcm.size - offset)
            val written = target.write(wav.pcm, offset, size, AudioTrack.WRITE_BLOCKING)
            if (written <= 0) throw IllegalStateException("AudioTrack write failed: $written")
            offset += written
        }
        framesWritten += wav.pcm.size / (BYTES_PER_FRAME * channelCount)
    }

    /** Suspend until every written frame has been played (or the safety deadline passes). */
    suspend fun drain() {
        val current = track ?: return
        val deadline = SystemClock.uptimeMillis() + DRAIN_TIMEOUT_MS
        while (current.playbackHeadPosition.toLong() < framesWritten &&
            SystemClock.uptimeMillis() < deadline
        ) {
            // Cancelling (stop) must release the track immediately instead of letting the
            // already-buffered tail play out.
            currentCoroutineContext().ensureActive()
            delay(DRAIN_POLL_MS)
        }
    }

    fun release() {
        track?.let {
            runCatching { it.pause() }
            runCatching { it.flush() }
            runCatching { it.release() }
        }
        track = null
        framesWritten = 0
    }

    private fun createTrack(sampleRate: Int, channelCount: Int): AudioTrack {
        val channelMask = if (channelCount == 1) {
            AudioFormat.CHANNEL_OUT_MONO
        } else {
            AudioFormat.CHANNEL_OUT_STEREO
        }
        val minBuffer = AudioTrack.getMinBufferSize(
            sampleRate,
            channelMask,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        val bufferSize = maxOf(minBuffer * 2, sampleRate * channelCount * BYTES_PER_FRAME / 5)
        return AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build(),
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(sampleRate)
                    .setChannelMask(channelMask)
                    .build(),
            )
            .setBufferSizeInBytes(bufferSize)
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
    }

    private companion object {
        const val BYTES_PER_FRAME = 2
        const val WRITE_CHUNK_BYTES = 4096
        const val DRAIN_POLL_MS = 20L
        const val DRAIN_TIMEOUT_MS = 120_000L
    }
}

internal class WavPcm(
    val sampleRate: Int,
    val channelCount: Int,
    val pcm: ByteArray,
) {
    companion object {
        fun parse(bytes: ByteArray): WavPcm {
            require(bytes.size >= 44) { "WAV is too short" }
            require(bytes.ascii(0, 4) == "RIFF" && bytes.ascii(8, 4) == "WAVE") {
                "WAV header missing"
            }
            var offset = 12
            var sampleRate = 0
            var channelCount = 0
            var bitsPerSample = 0
            var dataStart = -1
            var dataSize = -1
            while (offset + 8 <= bytes.size) {
                val id = bytes.ascii(offset, 4)
                val size = bytes.leInt(offset + 4)
                val body = offset + 8
                when (id) {
                    "fmt " -> {
                        require(size >= 16 && body + 16 <= bytes.size) { "WAV fmt chunk malformed" }
                        val format = bytes.leShort(body)
                        channelCount = bytes.leShort(body + 2)
                        sampleRate = bytes.leInt(body + 4)
                        bitsPerSample = bytes.leShort(body + 14)
                        require((format == 1 || format == 0xFFFE) && bitsPerSample == 16) {
                            "WAV is not 16-bit PCM"
                        }
                    }
                    "data" -> {
                        dataStart = body
                        dataSize = if (size <= 0 || body + size > bytes.size) {
                            bytes.size - body
                        } else {
                            size
                        }
                        break
                    }
                }
                if (size < 0) break
                offset = body + size + (size and 1)
            }
            require(sampleRate > 0 && channelCount in 1..2 && dataStart >= 0 && dataSize > 0) {
                "WAV has no PCM data"
            }
            return WavPcm(
                sampleRate = sampleRate,
                channelCount = channelCount,
                pcm = bytes.copyOfRange(dataStart, dataStart + dataSize),
            )
        }

        private fun ByteArray.ascii(offset: Int, length: Int): String =
            String(this, offset, length, Charsets.US_ASCII)

        private fun ByteArray.leInt(offset: Int): Int =
            (this[offset].toInt() and 0xFF) or
                ((this[offset + 1].toInt() and 0xFF) shl 8) or
                ((this[offset + 2].toInt() and 0xFF) shl 16) or
                ((this[offset + 3].toInt() and 0xFF) shl 24)

        private fun ByteArray.leShort(offset: Int): Int =
            (this[offset].toInt() and 0xFF) or ((this[offset + 1].toInt() and 0xFF) shl 8)
    }
}

/** Plays a short sample through one explicitly selected engine without changing chat playback. */
class TtsEngineTester(context: Context) {
    private val appContext = context.applicationContext
    private val _state = MutableStateFlow(TtsTestState())
    val state: StateFlow<TtsTestState> = _state.asStateFlow()

    private var tts: TextToSpeech? = null
    private var pendingInitStatus: Int? = null

    fun test(engine: TtsEngineInfo, text: String) {
        stop()
        _state.value = TtsTestState(engine.packageName, TtsTestStatus.TESTING)
        val utteranceId = "tts-test-${System.nanoTime()}"
        val listener = TextToSpeech.OnInitListener { status ->
            val instance = tts
            if (instance == null) {
                pendingInitStatus = status
            } else {
                handleInit(instance, status, engine.packageName, utteranceId, text)
            }
        }
        val instance = runCatching { TextToSpeech(appContext, listener, engine.packageName) }
            .getOrElse {
                _state.value = TtsTestState(engine.packageName, TtsTestStatus.FAILURE, it.message)
                return
            }
        tts = instance
        pendingInitStatus?.let { status ->
            pendingInitStatus = null
            handleInit(instance, status, engine.packageName, utteranceId, text)
        }
    }

    private fun handleInit(
        engine: TextToSpeech,
        status: Int,
        packageName: String,
        utteranceId: String,
        text: String,
    ) {
        if (status != TextToSpeech.SUCCESS) {
            engine.shutdown()
            if (tts === engine) tts = null
            _state.value = TtsTestState(packageName, TtsTestStatus.FAILURE, "初始化失败")
            return
        }
        val language = engine.setLanguage(Locale.getDefault())
        if (language == TextToSpeech.LANG_MISSING_DATA || language == TextToSpeech.LANG_NOT_SUPPORTED) {
            engine.setLanguage(Locale.ENGLISH)
        }
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) = Unit

            override fun onDone(utteranceId: String?) {
                _state.value = TtsTestState(packageName, TtsTestStatus.SUCCESS)
            }

            @Deprecated("Required override")
            override fun onError(utteranceId: String?) {
                _state.value = TtsTestState(packageName, TtsTestStatus.FAILURE, "播放失败")
            }

            override fun onError(utteranceId: String?, errorCode: Int) {
                _state.value = TtsTestState(packageName, TtsTestStatus.FAILURE, "播放失败 ($errorCode)")
            }
        })
        val result = engine.speak(text, TextToSpeech.QUEUE_FLUSH, null, utteranceId)
        if (result == TextToSpeech.ERROR) {
            _state.value = TtsTestState(packageName, TtsTestStatus.FAILURE, "引擎拒绝播放")
        }
    }

    fun stop() {
        tts?.stop()
        tts?.shutdown()
        tts = null
        pendingInitStatus = null
        if (_state.value.status == TtsTestStatus.TESTING) {
            _state.value = TtsTestState()
        }
    }

    fun shutdown() = stop()
}

/** Cloud test player for a selected MiMo preset voice. */
class MiMoTtsTester(context: Context) {
    private val appContext = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val _state = MutableStateFlow(MiMoTtsTestState())
    val state: StateFlow<MiMoTtsTestState> = _state.asStateFlow()

    private var job: Job? = null
    private var player: MediaPlayer? = null
    private var currentFile: java.io.File? = null

    fun test(voiceId: String, model: String, instructions: String, text: String) {
        stop()
        _state.value = MiMoTtsTestState(voiceId, MiMoTtsTestStatus.TESTING)
        job = scope.launch {
            try {
                if (!ClawSeedAndroid.isInitialized) {
                    ClawSeedAndroid.awaitInit()
                }
                val bytes = ClawSeedAndroid.gatewayClient().synthesizeTts(
                    text = text,
                    model = model.ifBlank { "mimo-v2.5-tts" },
                    voice = voiceId,
                    instructions = instructions,
                ).getOrThrow()
                playWav(bytes)
                _state.value = MiMoTtsTestState(voiceId, MiMoTtsTestStatus.SUCCESS)
            } catch (_: CancellationException) {
                // stop() owns the state for a cancelled test.
            } catch (error: Exception) {
                Log.w(TAG, "MiMo voice test failed", error)
                _state.value = MiMoTtsTestState(
                    voiceId = voiceId,
                    status = MiMoTtsTestStatus.FAILURE,
                    errorMessage = error.message ?: "unknown error",
                )
            }
        }
    }

    private suspend fun playWav(bytes: ByteArray) {
        val file = withContext(Dispatchers.IO) {
            java.io.File.createTempFile("clawseed-mimo-test-", ".wav", appContext.cacheDir).also {
                it.writeBytes(bytes)
            }
        }
        currentFile = file
        suspendCancellableCoroutine<Unit> { continuation ->
            val media = MediaPlayer()
            player = media
            var released = false
            fun release() {
                if (released) return
                released = true
                runCatching { media.stop() }
                media.release()
                if (player === media) player = null
                file.delete()
                if (currentFile === file) currentFile = null
            }
            media.setOnPreparedListener { it.start() }
            media.setOnCompletionListener {
                release()
                if (continuation.isActive) continuation.resume(Unit)
            }
            media.setOnErrorListener { _, what, extra ->
                release()
                if (continuation.isActive) continuation.resumeWithException(
                    IllegalStateException("MediaPlayer error $what/$extra"),
                )
                true
            }
            continuation.invokeOnCancellation { release() }
            try {
                media.setDataSource(file.absolutePath)
                media.prepareAsync()
            } catch (error: Exception) {
                release()
                if (continuation.isActive) continuation.resumeWithException(error)
            }
        }
    }

    fun stop() {
        job?.cancel()
        job = null
        player?.let { media ->
            runCatching { media.stop() }
            media.release()
        }
        player = null
        currentFile?.delete()
        currentFile = null
        if (_state.value.status == MiMoTtsTestStatus.TESTING) {
            _state.value = MiMoTtsTestState()
        }
    }

    fun shutdown() {
        stop()
        scope.coroutineContext.cancel()
    }

    companion object { private const val TAG = "ClawSeedMiMoTest" }
}
