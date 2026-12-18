package dev.clawseed.sdk.android

import android.content.Context
import dev.clawseed.sdk.core.ClawSeedConfig
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.EmbeddingDownloadProgress
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

import dev.clawseed.sdk.android.cetp.ExternalToolBridge

/**
 * Android-specific SDK entry point that stores application-scoped configuration
 * and exposes singleton helpers.
 */
object ClawSeedAndroid {
    @Volatile private var _context: Context? = null
    @Volatile private var _config: ClawSeedConfig? = null
    @Volatile private var _chatSessionStore: ChatSessionStore? = null
    @Volatile private var _sessionManager: SessionManager? = null
    @Volatile private var _gatewayClient: GatewayClient? = null
    @Volatile private var _externalToolBridge: ExternalToolBridge? = null
    private var _downloadProgressFlow: StateFlow<EmbeddingDownloadProgress?> = MutableStateFlow(null).asStateFlow()
    @Volatile
    private var _initialized = false
    private val initLock = Object()

    /** Returns whether [init] has completed successfully. */
    val isInitialized: Boolean get() = _initialized

    /** Initializes the Android SDK singleton state. Call once from `Application.onCreate()`. */
    fun init(context: Context, config: ClawSeedConfig) {
        synchronized(initLock) {
            _context = context.applicationContext
            _config = config
            _gatewayClient = GatewayClient(
                baseUrl = config.gatewayUrl,
                authTokenProvider = config.authTokenProvider,
            )
            _externalToolBridge = ExternalToolBridge(context.applicationContext).also {
                it.startWatching()
            }
            // Create the process-wide store and SessionManager eagerly under the
            // same lock so Service and UI never race into separate instances.
            val store = _chatSessionStore ?: ChatSessionStore().also { _chatSessionStore = it }
            if (_sessionManager == null) {
                _sessionManager = SessionManager(config, chatStoreProvider = { store })
            }
            _initialized = true
            initLock.notifyAll()
        }
    }

    /** Returns the singleton app-level chat session projection store. */
    fun chatSessionStore(): ChatSessionStore {
        _chatSessionStore?.let { return it }
        synchronized(initLock) {
            return _chatSessionStore ?: ChatSessionStore().also { _chatSessionStore = it }
        }
    }

    /** Store accessor that does not allocate before SDK initialization. */
    fun chatSessionStoreOrNull(): ChatSessionStore? = _chatSessionStore

    /** Returns the singleton [SessionManager] for the current process. */
    fun sessionManager(): SessionManager {
        _sessionManager?.let { return it }
        val config = _config ?: error("ClawSeedAndroid not initialized. Call init() first.")
        synchronized(initLock) {
            if (_sessionManager == null) {
                val store = _chatSessionStore ?: ChatSessionStore().also { _chatSessionStore = it }
                _sessionManager = SessionManager(config, chatStoreProvider = { store })
            }
            return _sessionManager!!
        }
    }

    /** Returns a [GatewayClient] configured from the latest [init] call. */
    fun gatewayClient(): GatewayClient {
        return _gatewayClient ?: error("ClawSeedAndroid not initialized. Call init() first.")
    }

    /** Returns the singleton [ExternalToolBridge] for discovering and bridging CETP tools. */
    fun externalToolBridge(): ExternalToolBridge {
        return _externalToolBridge ?: error("ClawSeedAndroid not initialized. Call init() first.")
    }

    /** Registers the download progress flow from the embedded gateway. Called by the hosting service. */
    fun setDownloadProgress(flow: StateFlow<EmbeddingDownloadProgress?>) {
        _downloadProgressFlow = flow
    }

    /** Returns the current embedding download progress, or null if no download is active. */
    fun downloadProgress(): StateFlow<EmbeddingDownloadProgress?> = _downloadProgressFlow

    private var _embeddingModelAvailabilityChecker: (() -> Boolean)? = null

    fun setEmbeddingModelAvailabilityChecker(checker: () -> Boolean) {
        _embeddingModelAvailabilityChecker = checker
    }

    fun isEmbeddingModelDownloaded(): Boolean = _embeddingModelAvailabilityChecker?.invoke() == true

    private var _embeddingModelDownloader: (suspend () -> Unit)? = null

    /** Registers the Android-owned embedding model download action. */
    fun setEmbeddingModelDownloadHandler(handler: suspend () -> Unit) {
        _embeddingModelDownloader = handler
    }

    /** Downloads the embedding model without involving the Rust gateway. */
    suspend fun downloadEmbeddingModel() {
        _embeddingModelDownloader?.invoke()
            ?: error("Embedding model downloader not registered")
    }

    private var _embeddingModelDeleteHandler: (() -> Boolean)? = null

    fun setEmbeddingModelDeleteHandler(handler: () -> Boolean) {
        _embeddingModelDeleteHandler = handler
    }

    fun deleteEmbeddingModel(): Boolean =
        _embeddingModelDeleteHandler?.invoke() ?: error("Embedding model delete handler not registered")

    private var _gatewayRestarter: (suspend () -> Unit)? = null

    /** Registers a callback that restarts the embedded gateway process. Called by the hosting service. */
    fun setGatewayRestarter(restarter: suspend () -> Unit) {
        _gatewayRestarter = restarter
    }

    /** Restarts the embedded gateway. Throws if no restarter has been registered. */
    suspend fun restartGateway() {
        _gatewayRestarter?.invoke() ?: error("Gateway restarter not registered")
    }

    internal val context: Context get() = _context ?: error("ClawSeedAndroid not initialized.")

    /** Suspends until [init] has completed. */
    suspend fun awaitInit() {
        while (!_initialized) {
            kotlinx.coroutines.delay(200)
        }
    }
}
