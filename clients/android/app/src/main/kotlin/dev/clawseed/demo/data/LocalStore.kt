package dev.clawseed.demo.data

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.floatPreferencesKey
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map

private val Context.dataStore: DataStore<Preferences> by preferencesDataStore(name = "clawseed_prefs")

class LocalStore(private val context: Context) {

    private val store get() = context.dataStore

    // Persona used when a new conversation does not specify an explicit target.
    private val KEY_DEFAULT_PERSONA = stringPreferencesKey("default_persona")

    val defaultPersonaName: Flow<String?> = store.data.map { prefs ->
        prefs[KEY_DEFAULT_PERSONA]?.takeIf { it.isNotBlank() }
    }

    suspend fun setDefaultPersonaName(name: String?) {
        store.edit { prefs ->
            val normalized = name?.trim().orEmpty()
            if (normalized.isBlank()) prefs.remove(KEY_DEFAULT_PERSONA)
            else prefs[KEY_DEFAULT_PERSONA] = normalized
        }
    }

    // One JSON object keeps persona-specific suggestions in the normal configuration backup.
    private val suggestionCardsKey = stringPreferencesKey("persona_suggestion_cards")
    val suggestionCards: Flow<String> = store.data.map { it[suggestionCardsKey] ?: "{}" }

    suspend fun setSuggestionCards(persona: String?, cardsJson: String?) {
        store.edit { prefs ->
            val all = runCatching { org.json.JSONObject(prefs[suggestionCardsKey] ?: "{}") }
                .getOrElse { org.json.JSONObject() }
            val key = if (persona == null) "default" else "persona:$persona"
            if (cardsJson == null) all.remove(key) else all.put(key, org.json.JSONArray(cardsJson))
            prefs[suggestionCardsKey] = all.toString()
        }
    }

    suspend fun moveSuggestionCards(oldPersona: String, newPersona: String) {
        store.edit { prefs ->
            val all = runCatching { org.json.JSONObject(prefs[suggestionCardsKey] ?: "{}") }
                .getOrElse { org.json.JSONObject() }
            val oldKey = "persona:$oldPersona"
            val cards = all.optJSONArray(oldKey)
            if (cards != null) {
                all.put("persona:$newPersona", cards)
                all.remove(oldKey)
                prefs[suggestionCardsKey] = all.toString()
            }
        }
    }

    // --- Active session ID ---
    private val KEY_SESSION_ID = stringPreferencesKey("active_session_id")

    val activeSessionId: Flow<String?> = store.data.map { it[KEY_SESSION_ID] }

    suspend fun setActiveSessionId(id: String?) {
        store.edit { prefs ->
            if (id != null) prefs[KEY_SESSION_ID] = id else prefs.remove(KEY_SESSION_ID)
        }
    }

    // --- Conversation history preferences (JSON strings preserve preference export/import) ---
    private val KEY_PINNED_SESSION_IDS = stringPreferencesKey("pinned_session_ids")
    private val KEY_COLLAPSED_PERSONAS = stringPreferencesKey("collapsed_history_personas")
    private val KEY_TASK_BOUND_SESSION_IDS = stringPreferencesKey("task_bound_session_ids")

    val pinnedSessionIds: Flow<Set<String>> = store.data.map { prefs ->
        decodeHistoryKeys(prefs[KEY_PINNED_SESSION_IDS].orEmpty())
    }

    val collapsedHistoryPersonas: Flow<Set<String>> = store.data.map { prefs ->
        decodeHistoryKeys(prefs[KEY_COLLAPSED_PERSONAS].orEmpty())
    }

    /** Task-bound session IDs already synced to the gateway. */
    val taskBoundSessionIds: Flow<Set<String>> = store.data.map { prefs ->
        decodeHistoryKeys(prefs[KEY_TASK_BOUND_SESSION_IDS].orEmpty())
    }

    suspend fun setTaskBoundSessionIds(ids: Set<String>) {
        store.edit { prefs ->
            prefs[KEY_TASK_BOUND_SESSION_IDS] = encodeHistoryKeys(ids)
        }
    }

    suspend fun toggleHistoryPersonaCollapsed(key: String) {
        store.edit { prefs ->
            val keys = decodeHistoryKeys(prefs[KEY_COLLAPSED_PERSONAS].orEmpty()).toMutableSet()
            if (!keys.remove(key)) keys.add(key)
            prefs[KEY_COLLAPSED_PERSONAS] = encodeHistoryKeys(keys)
        }
    }

    suspend fun toggleSessionPinned(sessionId: String) {
        store.edit { prefs ->
            val ids = decodeHistoryKeys(prefs[KEY_PINNED_SESSION_IDS].orEmpty()).toMutableSet()
            if (!ids.remove(sessionId)) ids.add(sessionId)
            prefs[KEY_PINNED_SESSION_IDS] = encodeHistoryKeys(ids)
        }
    }

    suspend fun removePinnedSessions(sessionIds: Set<String>) {
        store.edit { prefs ->
            val ids = decodeHistoryKeys(prefs[KEY_PINNED_SESSION_IDS].orEmpty()).toMutableSet()
            ids.removeAll(sessionIds)
            prefs[KEY_PINNED_SESSION_IDS] = encodeHistoryKeys(ids)
        }
    }

    private fun decodeHistoryKeys(value: String): Set<String> {
        if (value.isBlank()) return emptySet()
        return runCatching {
            val array = org.json.JSONArray(value)
            buildSet {
                for (index in 0 until array.length()) {
                    array.optString(index).takeIf { it.isNotBlank() }?.let(::add)
                }
            }
        }.getOrDefault(emptySet())
    }

    private fun encodeHistoryKeys(ids: Set<String>): String {
        val array = org.json.JSONArray()
        ids.filter { it.isNotBlank() }.sorted().forEach(array::put)
        return array.toString()
    }

    // --- Drawer filter chip order ---
    private val KEY_DRAWER_CHIP_ORDER = stringPreferencesKey("drawer_chip_order")

    val drawerChipOrder: Flow<List<String>> = store.data.map { prefs ->
        decodeStringList(prefs[KEY_DRAWER_CHIP_ORDER].orEmpty())
    }

    suspend fun setDrawerChipOrder(keys: List<String>) {
        store.edit { prefs ->
            prefs[KEY_DRAWER_CHIP_ORDER] = encodeStringList(keys)
        }
    }

    private fun decodeStringList(value: String): List<String> {
        if (value.isBlank()) return emptyList()
        return runCatching {
            val array = org.json.JSONArray(value)
            buildList {
                for (index in 0 until array.length()) {
                    array.optString(index).takeIf { it.isNotBlank() }?.let(::add)
                }
            }
        }.getOrDefault(emptyList())
    }

    private fun encodeStringList(values: List<String>): String {
        val array = org.json.JSONArray()
        values.filter { it.isNotBlank() }.forEach(array::put)
        return array.toString()
    }

    // --- Draft message ---
    private val KEY_DRAFT = stringPreferencesKey("draft_message")

    val draftMessage: Flow<String> = store.data.map { it[KEY_DRAFT] ?: "" }

    suspend fun setDraftMessage(text: String) {
        store.edit { prefs ->
            if (text.isNotEmpty()) prefs[KEY_DRAFT] = text else prefs.remove(KEY_DRAFT)
        }
    }

    // --- Bearer token ---
    private val KEY_BEARER_TOKEN = stringPreferencesKey("bearer_token")

    val bearerToken: Flow<String?> = store.data.map { it[KEY_BEARER_TOKEN] }

    suspend fun setBearerToken(token: String?) {
        store.edit { prefs ->
            if (token != null) prefs[KEY_BEARER_TOKEN] = token else prefs.remove(KEY_BEARER_TOKEN)
        }
    }

    // --- Theme mode (light / dark / system) ---
    private val KEY_THEME_MODE = stringPreferencesKey("theme_mode")

    val themeMode: Flow<String> = store.data.map { it[KEY_THEME_MODE] ?: "system" }

    suspend fun setThemeMode(mode: String) {
        store.edit { prefs -> prefs[KEY_THEME_MODE] = mode }
    }

    // --- OLED mode (pure black background in dark theme) ---
    private val KEY_OLED_MODE = booleanPreferencesKey("oled_mode")

    val oledMode: Flow<Boolean> = store.data.map { it[KEY_OLED_MODE] ?: false }

    suspend fun setOledMode(enabled: Boolean) {
        store.edit { prefs -> prefs[KEY_OLED_MODE] = enabled }
    }

    // --- Theme color (id of an AppAccent preset, or "custom") ---
    private val KEY_ACCENT = stringPreferencesKey("accent_id")

    val accentId: Flow<String> = store.data.map { it[KEY_ACCENT] ?: "mist" }

    suspend fun setAccentId(id: String) {
        store.edit { prefs -> prefs[KEY_ACCENT] = id }
    }

    // --- Custom theme colour hue in degrees; 224 is the default Sea Mist hue ---
    private val KEY_ACCENT_HUE = floatPreferencesKey("accent_hue")

    val accentHue: Flow<Float> = store.data.map { it[KEY_ACCENT_HUE] ?: 224f }

    suspend fun setAccentHue(hue: Float) {
        store.edit { prefs -> prefs[KEY_ACCENT_HUE] = hue }
    }

    // --- Haptic feedback (off by default) ---
    private val KEY_HAPTICS = booleanPreferencesKey("haptics_enabled")

    val hapticsEnabled: Flow<Boolean> = store.data.map { it[KEY_HAPTICS] ?: false }

    suspend fun setHapticsEnabled(enabled: Boolean) {
        store.edit { prefs -> prefs[KEY_HAPTICS] = enabled }
    }

    // --- Debug mode ---
    private val KEY_SHOW_DEBUG = booleanPreferencesKey("show_debug_info")

    val showDebugInfo: Flow<Boolean> = store.data.map { it[KEY_SHOW_DEBUG] ?: false }

    suspend fun setShowDebugInfo(enabled: Boolean) {
        store.edit { prefs -> prefs[KEY_SHOW_DEBUG] = enabled }
    }

    // --- Provider API keys (persisted locally to survive gateway masking) ---
    private val KEY_PROVIDER_KEYS = stringPreferencesKey("provider_api_keys")

    val providerApiKeys: Flow<Map<String, String>> = store.data.map { prefs ->
        val json = prefs[KEY_PROVIDER_KEYS] ?: "{}"
        parseApiKeyMap(json)
    }

    suspend fun setProviderApiKey(baseUrl: String, apiKey: String) {
        store.edit { prefs ->
            val current = parseApiKeyMap(prefs[KEY_PROVIDER_KEYS] ?: "{}")
            if (apiKey.isNotBlank()) {
                current[baseUrl] = apiKey
            } else {
                current.remove(baseUrl)
            }
            prefs[KEY_PROVIDER_KEYS] = serializeApiKeyMap(current)
        }
    }

    private fun parseApiKeyMap(json: String): MutableMap<String, String> {
        if (json.isBlank() || json == "{}") return mutableMapOf()
        val obj = org.json.JSONObject(json)
        val map = mutableMapOf<String, String>()
        for (key in obj.keys()) {
            map[key] = obj.getString(key)
        }
        return map
    }

    // --- App language mode (system / en / zh) ---
    private val KEY_LANGUAGE_MODE = stringPreferencesKey("language_mode")

    val languageMode: Flow<String> = store.data.map { it[KEY_LANGUAGE_MODE] ?: "system" }

    suspend fun setLanguageMode(mode: String) {
        store.edit { prefs -> prefs[KEY_LANGUAGE_MODE] = mode }
        // Mirror to SharedPreferences for synchronous LocaleHelper reads
        context.getSharedPreferences("clawseed_locale", Context.MODE_PRIVATE)
            .edit().putString("language_mode", mode).apply()
    }

    // --- Speech output (auto-play AI replies aloud) ---
    private val KEY_SPEECH_OUTPUT = booleanPreferencesKey("speech_output_enabled")

    val speechOutputEnabled: Flow<Boolean> = store.data.map { it[KEY_SPEECH_OUTPUT] ?: false }

    suspend fun setSpeechOutputEnabled(enabled: Boolean) {
        store.edit { prefs -> prefs[KEY_SPEECH_OUTPUT] = enabled }
    }

    // --- Speech backend (system / mimo) ---
    private val KEY_SPEECH_BACKEND = stringPreferencesKey("speech_backend")

    val speechBackend: Flow<String> = store.data.map { it[KEY_SPEECH_BACKEND] ?: "system" }

    suspend fun setSpeechBackend(backend: String) {
        store.edit { prefs -> prefs[KEY_SPEECH_BACKEND] = backend }
    }

    private val KEY_SPEECH_MODEL = stringPreferencesKey("speech_model")
    private val KEY_SPEECH_VOICE = stringPreferencesKey("speech_voice")
    private val KEY_SPEECH_INSTRUCTIONS = stringPreferencesKey("speech_instructions")

    val speechModel: Flow<String> = store.data.map { it[KEY_SPEECH_MODEL] ?: "mimo-v2.5-tts" }
    val speechVoice: Flow<String> = store.data.map { it[KEY_SPEECH_VOICE] ?: "Chloe" }
    val speechInstructions: Flow<String> = store.data.map { it[KEY_SPEECH_INSTRUCTIONS] ?: "" }

    suspend fun setSpeechModel(model: String) {
        store.edit { prefs -> prefs[KEY_SPEECH_MODEL] = model }
    }

    suspend fun setSpeechVoice(voice: String) {
        store.edit { prefs -> prefs[KEY_SPEECH_VOICE] = voice }
    }

    suspend fun setSpeechInstructions(instructions: String) {
        store.edit { prefs -> prefs[KEY_SPEECH_INSTRUCTIONS] = instructions }
    }

    // --- Skipped app update version (exact version name, e.g. "2.5.0") ---
    private val KEY_SKIPPED_UPDATE_VERSION = stringPreferencesKey("skipped_update_version")

    val skippedUpdateVersion: Flow<String?> = store.data.map { it[KEY_SKIPPED_UPDATE_VERSION] }

    suspend fun setSkippedUpdateVersion(version: String?) {
        store.edit { prefs ->
            if (version != null) prefs[KEY_SKIPPED_UPDATE_VERSION] = version
            else prefs.remove(KEY_SKIPPED_UPDATE_VERSION)
        }
    }

    // --- Automatic update checks (on by default) ---
    private val KEY_AUTO_CHECK_UPDATES = booleanPreferencesKey("auto_check_updates")

    val autoCheckUpdates: Flow<Boolean> = store.data.map { it[KEY_AUTO_CHECK_UPDATES] ?: true }

    suspend fun setAutoCheckUpdates(enabled: Boolean) {
        store.edit { prefs -> prefs[KEY_AUTO_CHECK_UPDATES] = enabled }
    }

    private val KEY_LAST_UPDATE_CHECK_AT = longPreferencesKey("last_update_check_at")

    val lastUpdateCheckAt: Flow<Long> = store.data.map { it[KEY_LAST_UPDATE_CHECK_AT] ?: 0L }

    suspend fun setLastUpdateCheckAt(timeMillis: Long) {
        store.edit { prefs -> prefs[KEY_LAST_UPDATE_CHECK_AT] = timeMillis }
    }

    private val KEY_AVAILABLE_UPDATE_VERSION = stringPreferencesKey("available_update_version")

    val availableUpdateVersion: Flow<String?> = store.data.map { it[KEY_AVAILABLE_UPDATE_VERSION] }

    suspend fun setAvailableUpdateVersion(version: String?) {
        store.edit { prefs ->
            if (version != null) prefs[KEY_AVAILABLE_UPDATE_VERSION] = version
            else prefs.remove(KEY_AVAILABLE_UPDATE_VERSION)
        }
    }

    private val KEY_AVAILABLE_UPDATE_INFO = stringPreferencesKey("available_update_info")

    val availableUpdateInfoJson: Flow<String?> = store.data.map { it[KEY_AVAILABLE_UPDATE_INFO] }

    suspend fun setAvailableUpdateInfoJson(json: String?) {
        store.edit { prefs ->
            if (json != null) prefs[KEY_AVAILABLE_UPDATE_INFO] = json
            else prefs.remove(KEY_AVAILABLE_UPDATE_INFO)
        }
    }

    /** Atomically keep the red-dot version and full update payload in sync. */
    suspend fun setAvailableUpdate(version: String?, infoJson: String?) {
        store.edit { prefs ->
            if (version != null) prefs[KEY_AVAILABLE_UPDATE_VERSION] = version
            else prefs.remove(KEY_AVAILABLE_UPDATE_VERSION)
            if (infoJson != null) prefs[KEY_AVAILABLE_UPDATE_INFO] = infoJson
            else prefs.remove(KEY_AVAILABLE_UPDATE_INFO)
        }
    }

    // --- First-run Linux runtime prompt (one-shot, fresh installs only) ---
    private val KEY_RUNTIME_PROMPT_SHOWN = booleanPreferencesKey("runtime_prompt_shown")

    val runtimePromptShown: Flow<Boolean> = store.data.map { it[KEY_RUNTIME_PROMPT_SHOWN] ?: false }

    suspend fun setRuntimePromptShown(shown: Boolean) {
        store.edit { prefs ->
            if (shown) prefs[KEY_RUNTIME_PROMPT_SHOWN] = true
            else prefs.remove(KEY_RUNTIME_PROMPT_SHOWN)
        }
    }

    // --- Export/import all preferences (for data transfer) ---

    /** Exports all preference keys with type information for round-trip fidelity.
     *  The first-run prompt marker stays device-local: restoring a backup on a
     *  fresh install should still offer to install the Linux runtime. */
    suspend fun exportAllPreferences(): Map<String, Map<String, Any?>> {
        val prefs = store.data.first()
        val deviceLocal = setOf(KEY_RUNTIME_PROMPT_SHOWN.name)
        return prefs.asMap().filterKeys { it.name !in deviceLocal }.map { (key, value) ->
            key.name to mapOf(
                "type" to when (value) {
                    is String -> "string"
                    is Boolean -> "boolean"
                    is Long -> "long"
                    is Int -> "int"
                    is Float -> "float"
                    else -> "string"
                },
                "value" to value,
            )
        }.associate { it.first to it.second }
    }

    /** Imports preferences from a typed map. Preserves the type of each value. */
    suspend fun importPreferences(data: Map<String, Map<String, Any?>>) {
        store.edit { prefs ->
            for ((keyName, entry) in data) {
                val type = entry["type"] as? String ?: "string"
                val value = entry["value"]
                when (type) {
                    "string" -> prefs[stringPreferencesKey(keyName)] = value as? String ?: ""
                    "boolean" -> prefs[booleanPreferencesKey(keyName)] = value as? Boolean ?: false
                    "long" -> prefs[longPreferencesKey(keyName)] = (value as? Number)?.toLong() ?: 0L
                    "int" -> prefs[intPreferencesKey(keyName)] = (value as? Number)?.toInt() ?: 0
                    "float" -> prefs[floatPreferencesKey(keyName)] = (value as? Number)?.toFloat() ?: 0f
                }
            }
        }
    }

    private fun serializeApiKeyMap(map: Map<String, String>): String {
        if (map.isEmpty()) return "{}"
        val obj = org.json.JSONObject()
        for ((k, v) in map) {
            obj.put(k, v)
        }
        return obj.toString()
    }
}
