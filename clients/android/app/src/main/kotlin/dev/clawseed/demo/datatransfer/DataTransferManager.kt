package dev.clawseed.demo.datatransfer

import android.content.Context
import android.net.Uri
import android.util.Log
import androidx.documentfile.provider.DocumentFile
import dev.clawseed.demo.BuildConfig
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.i18n.label
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.scheduled.ScheduledTaskManager
import dev.clawseed.demo.scheduled.ScheduledTaskStore
import dev.clawseed.demo.ui.persona.PersonaAvatarStorage
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.embedded.GatewayConfigManager
import dev.clawseed.sdk.core.model.ProfileImportStrategy as SdkProfileImportStrategy
import dev.clawseed.sdk.core.model.UserProfileImportItem
import dev.clawseed.sdk.core.model.UserProfileImportResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream

/** Core orchestrator for data export/import operations. */
class DataTransferManager(private val context: Context) {

    private val configManager = GatewayConfigManager(context)
    private val localStore = LocalStore(context)
    private val taskStore = ScheduledTaskStore(context)
    private val json = Json { ignoreUnknownKeys = true; prettyPrint = true }
    private fun pluginArchive() = PluginArchive(File(configManager.workspaceDir(), ".clawseed/plugins"), configManager.ensureConfig())
    private fun workspaceArchive() = WorkspaceArchive(
        anchor = configManager.workspaceDir(),
        registry = File(configManager.workspaceDir(), "gateway/workspaces.json"),
    )
    private val webDav = WebDavSyncClient()

    data class LocalBackupResult(val name: String, val bytes: Long)
    data class LocalBackup(val name: String, val bytes: Long, val lastModified: Long, val uri: Uri)

    /** Writes an unencrypted ZIP backup into the user-selected persistent SAF directory. */
    suspend fun backupToLocal(
        categories: Set<DataCategory>,
        directoryUri: Uri,
    ): Result<LocalBackupResult> = withContext(Dispatchers.IO) {
        var temporary: File? = null
        try {
            require(categories.isNotEmpty()) { "Select at least one data category" }
            val directory = requireLocalDirectory(directoryUri)
            val name = webDavBackupFileName(categories)
            temporary = File.createTempFile("clawseed-local-", ".zip", context.cacheDir)
            FileOutputStream(temporary!!).use { output ->
                exportData(categories, output).getOrThrow()
            }
            directory.findFile(name)?.delete()
            val target = requireNotNull(directory.createFile("application/zip", name)) {
                "Could not create local backup"
            }
            context.contentResolver.openOutputStream(target.uri)?.use { output ->
                FileInputStream(temporary!!).use { input -> input.copyTo(output) }
            } ?: error("Could not open local backup")
            Result.success(LocalBackupResult(name, temporary!!.length()))
        } catch (error: Exception) {
            Result.failure(error)
        } finally {
            temporary?.delete()
        }
    }

    /** Removes old generated local backups while leaving unrelated files untouched. */
    suspend fun pruneLocalBackups(directoryUri: Uri, retainCount: Int): Result<Int> = withContext(Dispatchers.IO) {
        try {
            require(retainCount in 1..100) { "Retain count must be between 1 and 100" }
            val stale = requireLocalDirectory(directoryUri).listFiles()
                .filter { it.isFile && it.name?.startsWith("clawseed-") == true && it.name?.endsWith(".zip") == true }
                .sortedByDescending { it.lastModified() }
                .drop(retainCount)
            stale.forEach { require(it.delete()) { "Could not delete local backup ${it.name}" } }
            Result.success(stale.size)
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    suspend fun listLocalBackups(directoryUri: Uri): Result<List<LocalBackup>> = withContext(Dispatchers.IO) {
        try {
            Result.success(
                requireLocalDirectory(directoryUri).listFiles()
                    .filter { it.isFile && it.name?.startsWith("clawseed-") == true && it.name?.endsWith(".zip") == true }
                    .sortedByDescending { it.lastModified() }
                    .map { file ->
                        LocalBackup(
                            name = file.name.orEmpty(),
                            bytes = file.length(),
                            lastModified = file.lastModified(),
                            uri = file.uri,
                        )
                    },
            )
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    suspend fun restoreFromLocalBackup(
        backup: LocalBackup,
        categories: Set<DataCategory>,
        strategies: Map<DataCategory, ImportStrategy>,
    ): Result<ImportResult> = withContext(Dispatchers.IO) {
        try {
            require(categories.isNotEmpty()) { "Select at least one data category" }
            Result.success(
                context.contentResolver.openInputStream(backup.uri)?.use { input ->
                    importData(input, categories, strategies).getOrThrow()
                } ?: error("Could not open local backup"),
            )
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    private fun requireLocalDirectory(uri: Uri): DocumentFile =
        requireNotNull(DocumentFile.fromTreeUri(context, uri)) { "Local backup folder is unavailable" }
            .also { require(it.isDirectory && it.canWrite()) { "Local backup folder is not writable" } }

    /** Encrypts the selected export categories and atomically uploads them to WebDAV. */
    suspend fun backupToWebDav(
        categories: Set<DataCategory>,
        url: String,
        remotePath: String,
        username: String?,
        password: String?,
        encryptionPassword: String,
    ): Result<WebDavSyncClient.UploadResult> = withContext(Dispatchers.IO) {
        val tempDir = webDavTempDir()
        var archiveFile: File? = null
        try {
            archiveFile = File.createTempFile("clawseed-export-", ".zip", tempDir)
            require(categories.isNotEmpty()) { "Select at least one data category" }
            FileOutputStream(archiveFile!!).use { output ->
                exportData(categories, output).getOrThrow()
            }
            Result.success(webDav.uploadFile(
                url,
                remotePath,
                archiveFile!!,
                username,
                password,
                encryptionPassword,
            ).getOrThrow())
        } catch (error: Exception) {
            Result.failure(error)
        } finally {
            archiveFile?.delete()
            tempDir.delete()
        }
    }

    /** Downloads, decrypts, and imports a WebDAV archive using the selected strategies. */
    suspend fun restoreFromWebDav(
        categories: Set<DataCategory>,
        strategies: Map<DataCategory, ImportStrategy>,
        url: String,
        remotePath: String,
        username: String?,
        password: String?,
        encryptionPassword: String,
    ): Result<ImportResult> = withContext(Dispatchers.IO) {
        val tempDir = webDavTempDir()
        var archiveFile: File? = null
        try {
            archiveFile = File.createTempFile("clawseed-restore-", ".zip", tempDir)
            require(categories.isNotEmpty()) { "Select at least one data category" }
            webDav.downloadFile(
                url,
                remotePath,
                archiveFile!!,
                username,
                password,
                encryptionPassword,
            ).getOrThrow()
            Result.success(
                FileInputStream(archiveFile!!).use { input ->
                    importData(input, categories, strategies).getOrThrow()
                },
            )
        } catch (error: Exception) {
            Result.failure(error)
        } finally {
            archiveFile?.delete()
            tempDir.delete()
        }
    }

    /** Lists generated backup files stored in a WebDAV directory. */
    suspend fun listWebDavBackups(
        url: String,
        remoteDirectory: String,
        username: String?,
        password: String?,
    ): Result<List<WebDavSyncClient.RemoteBackup>> = withContext(Dispatchers.IO) {
        webDav.listBackups(url, remoteDirectory, username, password)
    }

    /** Deletes one generated backup file stored in a WebDAV directory. */
    suspend fun deleteWebDavBackup(
        url: String,
        remotePath: String,
        username: String?,
        password: String?,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        webDav.delete(url, remotePath, username, password)
    }

    /** Keeps the newest generated backups and deletes older generated files only. */
    suspend fun pruneWebDavBackups(
        url: String,
        remoteDirectory: String,
        username: String?,
        password: String?,
        retainCount: Int,
    ): Result<Int> = withContext(Dispatchers.IO) {
        try {
            require(retainCount in 1..100) { "Retain count must be between 1 and 100" }
            val backups = webDav.listBackups(url, remoteDirectory, username, password).getOrThrow()
            val stale = backups.drop(retainCount)
            stale.forEach { backup ->
                webDav.delete(url, backup.path, username, password).getOrThrow()
            }
            Result.success(stale.size)
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    /** Tests WebDAV URL, authentication, directory access, and write permission. */
    suspend fun testWebDavConnection(
        url: String,
        remoteDirectory: String,
        username: String?,
        password: String?,
    ): Result<WebDavConnectionTestResult> = withContext(Dispatchers.IO) {
        webDav.testConnection(url, remoteDirectory, username, password)
    }

    // --- Export ----------------------------------------------------------

    suspend fun exportData(
        categories: Set<DataCategory>,
        outputStream: OutputStream,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        archiveLock.withLock { exportArchive(categories, outputStream) }
    }

    private suspend fun exportArchive(categories: Set<DataCategory>, outputStream: OutputStream): Result<Unit> =
        try {
            val zipOut = ZipOutputStream(outputStream)
            // Write manifest
            val manifest = ExportManifest(
                timestamp = System.currentTimeMillis(),
                appVersion = BuildConfig.VERSION_NAME,
                categories = categories.map { it.name },
            )
            zipOut.putNextEntry(ZipEntry("manifest.json"))
            zipOut.write(json.encodeToString(ExportManifest.serializer(), manifest).toByteArray())
            zipOut.closeEntry()

            // Export each category
            val prefs = localStore.exportAllPreferences()
            val tasks = taskStore.tasksAsList()

            for (category in categories) {
                when (category) {
                    DataCategory.CONFIG -> exportConfig(zipOut, prefs, tasks)
                    DataCategory.MEMORY -> exportMemory(zipOut)
                    DataCategory.SESSIONS -> exportSessions(zipOut)
                    DataCategory.PLUGINS -> pluginArchive().export(zipOut)
                    DataCategory.SKILLS -> exportSkills(zipOut)
                    DataCategory.USER_PROFILE -> exportUserProfile(zipOut)
                    DataCategory.PERSONALITY -> exportPersonality(zipOut)
                    DataCategory.WORKSPACES -> workspaceArchive().export(zipOut)
                }
            }

            zipOut.finish()
            Log.i(TAG, "Export completed: ${categories.map { it.name }}")
            Result.success(Unit)
        } catch (e: Exception) {
            Result.failure(e)
        }

    private fun exportConfig(
        zipOut: ZipOutputStream,
        prefs: Map<String, Map<String, Any?>>,
        tasks: List<ScheduledTask>,
    ) {
        // clawseed.toml
        ArchiveFiles.exportConfig(zipOut, configManager.configFile())

        // preferences.json — serialize as JSON string map manually since Map<String, Any?> isn't @Serializable
        val prefsJson = serializePreferencesMap(prefs)
        zipOut.putNextEntry(ZipEntry("config/preferences.json"))
        zipOut.write(prefsJson.toByteArray())
        zipOut.closeEntry()

        BackupSettingsArchive(WebDavSettingsStore(context).load(), WebDavAutoBackupStore(context).load()).write(zipOut)

        // scheduled_tasks.json
        zipOut.putNextEntry(ZipEntry("config/scheduled_tasks.json"))
        zipOut.write(json.encodeToString(tasks).toByteArray())
        zipOut.closeEntry()

        val avatarDir = PersonaAvatarStorage.avatarDir(context)
        if (avatarDir.exists()) {
            addDirectoryToZip(zipOut, avatarDir, "config/persona_avatars")
        }
    }

    private fun exportMemory(zipOut: ZipOutputStream) {
        val dbFile = configManager.memoryDbFile()
        if (dbFile.exists()) {
            configManager.checkpointWal(dbFile)
            ArchiveFiles.addFileToZip(zipOut, dbFile, "memory/brain.db")
        }
        val snapshot = File(configManager.workspaceDir(), "MEMORY_SNAPSHOT.md")
        if (snapshot.exists()) {
            ArchiveFiles.addFileToZip(zipOut, snapshot, "memory/MEMORY_SNAPSHOT.md")
        }
    }

    private fun exportSessions(zipOut: ZipOutputStream) {
        val dbFile = configManager.sessionsDbFile()
        if (dbFile.exists()) {
            configManager.checkpointWal(dbFile)
            ArchiveFiles.addFileToZip(zipOut, dbFile, "sessions/sessions.db")
        }
    }

    private fun exportSkills(zipOut: ZipOutputStream) {
        val skillsDir = configManager.skillsDir()
        if (!skillsDir.exists()) return
        for (skillDir in skillsDir.listFiles()?.filter { it.isDirectory } ?: emptyList()) {
            addDirectoryToZip(zipOut, skillDir, "skills/${skillDir.name}")
        }
    }

    private suspend fun exportUserProfile(zipOut: ZipOutputStream) {
        val profile = ClawSeedAndroid.gatewayClient().userProfile().getOrThrow()
        zipOut.putNextEntry(ZipEntry(UserProfileArchive.ENTRY_NAME))
        zipOut.write(UserProfileArchive.encode(profile).toByteArray())
        zipOut.closeEntry()
    }

    private fun exportPersonality(zipOut: ZipOutputStream) {
        val personalityDir = configManager.personalityDir()
        if (!personalityDir.exists()) return
        for (file in personalityDir.listFiles()?.filter { it.isFile } ?: emptyList()) {
            ArchiveFiles.addFileToZip(zipOut, file, "personality/${file.name}")
        }
        // Also check workspace root for SOUL.md (fallback location)
        val workspaceDir = configManager.workspaceDir()
        val PERSONALITY_FILES = listOf("SOUL.md", "IDENTITY.md", "USER.md", "AGENTS.md", "TOOLS.md", "HEARTBEAT.md", "BOOTSTRAP.md", "MEMORY.md")
        for (name in PERSONALITY_FILES) {
            val rootFile = File(workspaceDir, name)
            if (rootFile.exists() && !File(personalityDir, name).exists()) {
                ArchiveFiles.addFileToZip(zipOut, rootFile, "personality/${name}")
            }
        }
    }

    // --- Import ---------------------------------------------------------

    suspend fun importData(
        inputStream: InputStream,
        categories: Set<DataCategory>,
        strategies: Map<DataCategory, ImportStrategy>,
    ): Result<ImportResult> = withContext(Dispatchers.IO) {
        archiveLock.withLock { importArchive(inputStream, categories, strategies) }
    }

    private suspend fun importArchive(inputStream: InputStream, categories: Set<DataCategory>, strategies: Map<DataCategory, ImportStrategy>): Result<ImportResult> {
        val tempDir = java.nio.file.Files.createTempDirectory(context.cacheDir.toPath(), "clawseed-import-").toFile()
        return try {

            // Extract ZIP to temp directory
            val zipIn = ZipInputStream(inputStream)
            var entry = zipIn.nextEntry
            var manifest: ExportManifest? = null

            while (entry != null) {
                val targetFile = File(tempDir, entry.name).canonicalFile
                require(targetFile.toPath().startsWith(tempDir.canonicalFile.toPath()) && targetFile != tempDir) { "Invalid backup entry" }
                if (entry.isDirectory) {
                    targetFile.mkdirs()
                } else {
                    targetFile.parentFile?.mkdirs()
                    FileOutputStream(targetFile).use { out ->
                        zipIn.copyTo(out)
                    }
                }
                if (entry.name == "manifest.json") {
                    manifest = json.decodeFromString<ExportManifest>(targetFile.readText())
                }
                entry = zipIn.nextEntry
            }
            zipIn.close()

            if (manifest == null) {
                throw IllegalArgumentException(context.getString(R.string.data_export_missing_manifest))
            }
            if (manifest.version > ExportManifest.CURRENT_VERSION) {
                throw IllegalArgumentException(context.getString(R.string.data_export_version_incompatible, manifest.version, ExportManifest.CURRENT_VERSION))
            }

            // Check which categories are available in the ZIP
            val availableInZip = manifest.categories.mapNotNull { name ->
                DataCategory.entries.find { it.name == name }
            }.toSet()

            val warnings = mutableListOf<String>()
            val errors = mutableListOf<String>()
            val restoringPlugins = DataCategory.PLUGINS in categories && DataCategory.PLUGINS in availableInZip
            val previousPlugins = if (restoringPlugins) pluginArchive().states() else emptyMap()
            var plugins = PluginArchive.Restored(0, 0)
            var importedSkills = 0
            var importedMemories = 0
            var importedSessions = 0
            var importedMessages = 0
            var importedPersonalityFiles = 0
            var importedProfileItems = 0
            var skippedProfileItems = 0
            var importedProfile = false
            var importedBackupSettings = false
            var importedConfig = false
            var importedTasks = 0
            var importedWorkspaceFiles = 0
            var skippedWorkspaceFiles = 0

            for (category in categories.sortedBy { if (it == DataCategory.PLUGINS) 1 else 0 }) {
                if (category !in availableInZip) {
                    warnings.add(context.getString(R.string.data_export_missing_category, category.label(context)))
                    continue
                }
                try {
                    when (category) {
                        DataCategory.CONFIG -> {
                            importedConfig = importConfig(tempDir)
                            val backup = BackupSettingsArchive.read(tempDir)
                            if (backup != null) {
                                val grants = context.contentResolver.persistedUriPermissions
                                    .filter { it.isReadPermission && it.isWritePermission }
                                    .map { it.uri.toString() }
                                val autoStore = WebDavAutoBackupStore(context)
                                val auto = backup.restoredPlan(grants, autoStore.load().localDirectoryUri)
                                WebDavSettingsStore(context).save(backup.webDav)
                                autoStore.save(auto)
                                importedBackupSettings = true
                                WebDavAutoBackupScheduler.apply(context, auto)
                                if (auto.enabled && auto.destination != AutoBackupDestination.WEBDAV && auto.localDirectoryUri == null) {
                                    warnings.add(context.getString(R.string.data_webdav_auto_local_directory_missing))
                                }
                            }
                            importedTasks = importScheduledTasks(tempDir)
                        }
                        DataCategory.MEMORY -> {
                            val strategy = strategies[category] ?: ImportStrategy.MERGE
                            importedMemories = importMemory(tempDir, strategy)
                        }
                        DataCategory.SESSIONS -> {
                            val strategy = strategies[category] ?: ImportStrategy.APPEND
                            val result = importSessions(tempDir, strategy)
                            importedSessions = result.first
                            importedMessages = result.second
                        }
                        DataCategory.PLUGINS -> {
                            plugins = pluginArchive().restore(tempDir.resolve("plugins"),
                                strategies[category] == ImportStrategy.REPLACE, previousPlugins)
                        }
                        DataCategory.SKILLS -> {
                            val strategy = strategies[category] ?: ImportStrategy.MERGE
                            importedSkills = importSkills(tempDir, strategy)
                        }
                        DataCategory.USER_PROFILE -> {
                            val strategy = strategies[category] ?: ImportStrategy.MERGE
                            val result = importUserProfile(tempDir, strategy)
                            importedProfileItems = result.imported
                            skippedProfileItems = result.skipped
                            importedProfile = true
                        }
                        DataCategory.PERSONALITY -> {
                            importedPersonalityFiles = importPersonality(tempDir)
                        }
                        DataCategory.WORKSPACES -> {
                            val strategy = strategies[category] ?: ImportStrategy.MERGE
                            val restored = workspaceArchive().restore(
                                root = tempDir.resolve("workspaces"),
                                replace = strategy == ImportStrategy.REPLACE,
                            )
                            importedWorkspaceFiles = restored.written
                            skippedWorkspaceFiles = restored.skipped
                            for (title in restored.outside) {
                                warnings.add(context.getString(R.string.data_import_workspace_outside, title))
                            }
                            registerRestoredWorkspaces(restored.custom, warnings)
                        }
                    }
                } catch (e: Exception) {
                    errors.add(context.getString(R.string.data_category_import_failed, category.label(context), e.message ?: ""))
                    Log.e(TAG, "Import failed for ${category.name}", e)
                }
            }

            // The model is intentionally excluded from backups. Prepare it in the
            // Android layer before restarting a restored local-embedding gateway.
            var embeddingModelReady = true
            if (importedConfig && usesLocalEmbedding()) {
                try {
                    ClawSeedAndroid.downloadEmbeddingModel()
                } catch (e: Exception) {
                    embeddingModelReady = false
                    errors.add(context.getString(R.string.data_category_import_failed, "embedding model", e.message ?: ""))
                    Log.e(TAG, "Embedding model preparation failed during import", e)
                }
            }

            // Restart gateway if config or personality was imported
            if (embeddingModelReady && (importedConfig || importedPersonalityFiles > 0 || plugins.written > 0)) {
                try {
                    ClawSeedAndroid.restartGateway()
                } catch (e: Exception) {
                    warnings.add(context.getString(R.string.data_gateway_restart_failed))
                }
            }

            Result.success(ImportResult(
                importedSkills = importedSkills,
                importedPlugins = plugins.written,
                skippedPlugins = plugins.skipped,
                importedMemories = importedMemories,
                importedSessions = importedSessions,
                importedMessages = importedMessages,
                importedPersonalityFiles = importedPersonalityFiles,
                importedProfileItems = importedProfileItems,
                skippedProfileItems = skippedProfileItems,
                importedProfile = importedProfile,
                importedConfig = importedConfig,
                importedBackupSettings = importedBackupSettings,
                importedTasks = importedTasks,
                importedWorkspaceFiles = importedWorkspaceFiles,
                skippedWorkspaceFiles = skippedWorkspaceFiles,
                warnings = warnings,
                errors = errors,
            ))
        } catch (e: Exception) {
            Result.failure(e)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    private fun usesLocalEmbedding(): Boolean {
        val config = configManager.configFile()
        if (!config.isFile) return false
        val content = config.readText()
        return Regex("embedding_provider\\s*=\\s*\"local\"").containsMatchIn(content)
    }

    private suspend fun importConfig(tempDir: File): Boolean {
        if (!ArchiveFiles.restoreConfig(tempDir, configManager.configFile())) return false

        val importedPrefs = File(tempDir, "config/preferences.json")
        if (importedPrefs.exists()) {
            val prefsData = deserializePreferencesMap(importedPrefs.readText())
            localStore.importPreferences(prefsData)
        }

        val importedAvatarDir = File(tempDir, "config/persona_avatars")
        if (importedAvatarDir.exists()) {
            val localAvatarDir = PersonaAvatarStorage.avatarDir(context)
            localAvatarDir.deleteRecursively()
            importedAvatarDir.copyRecursively(localAvatarDir, overwrite = true)
        }

        return true
    }

    private suspend fun importScheduledTasks(tempDir: File): Int {
        val importedTasksFile = File(tempDir, "config/scheduled_tasks.json")
        if (!importedTasksFile.exists()) return 0
        val tasks = json.decodeFromString<List<ScheduledTask>>(importedTasksFile.readText())
        if (tasks.isNotEmpty()) {
            taskStore.importTasks(tasks)
            ScheduledTaskManager.rescheduleAll(context)
        }
        return tasks.size
    }

    private fun importMemory(tempDir: File, strategy: ImportStrategy): Int {
        val importedDb = File(tempDir, "memory/brain.db")
        if (!importedDb.exists()) return 0

        val liveDb = configManager.memoryDbFile()

        if (strategy == ImportStrategy.REPLACE) {
            // Replace: overwrite the live DB file
            if (liveDb.exists()) {
                liveDb.delete()
                // Also delete WAL/SHM files
                File(liveDb.absolutePath + "-wal").delete()
                File(liveDb.absolutePath + "-shm").delete()
            }
            liveDb.parentFile?.mkdirs()
            importedDb.copyTo(liveDb)
            return countMemories(liveDb)
        }

        // MERGE: insert new memories, keep existing
        if (!liveDb.exists()) {
            // No local DB — just copy the imported one
            liveDb.parentFile?.mkdirs()
            importedDb.copyTo(liveDb)
            return countMemories(liveDb)
        }

        return mergeMemories(importedDb, liveDb)
    }

    private fun mergeMemories(importedDb: File, liveDb: File): Int {
        val importedConn = android.database.sqlite.SQLiteDatabase.openDatabase(
            importedDb.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READONLY,
        )
        val liveConn = android.database.sqlite.SQLiteDatabase.openDatabase(
            liveDb.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READWRITE,
        )

        var inserted = 0
        liveConn.beginTransaction()
        try {
            val cursor = importedConn.rawQuery(
                "SELECT id, key, content, category, created_at, updated_at, session_id, namespace, importance FROM memories",
                null,
            )
            cursor.use {
                while (it.moveToNext()) {
                    val key = it.getString(1)
                    // Check if key already exists
                    val exists = liveConn.rawQuery("SELECT 1 FROM memories WHERE key = ?", arrayOf(key)).use { c ->
                        c.moveToFirst()
                    }
                    if (!exists) {
                        liveConn.execSQL(
                            "INSERT INTO memories (id, key, content, category, created_at, updated_at, session_id, namespace, importance) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                            arrayOf(
                                it.getString(0), key, it.getString(2), it.getString(3),
                                it.getString(4), it.getString(5), it.getString(6),
                                it.getString(7), it.getString(8),
                            ),
                        )
                        inserted++
                    }
                }
            }
            liveConn.setTransactionSuccessful()
        } finally {
            liveConn.endTransaction()
            importedConn.close()
            liveConn.close()
        }
        return inserted
    }

    private fun countMemories(dbFile: File): Int {
        if (!dbFile.exists()) return 0
        val db = android.database.sqlite.SQLiteDatabase.openDatabase(
            dbFile.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READONLY,
        )
        val count = db.rawQuery("SELECT COUNT(*) FROM memories", null).use { c ->
            if (c.moveToFirst()) c.getInt(0) else 0
        }
        db.close()
        return count
    }

    private fun importSessions(tempDir: File, strategy: ImportStrategy): Pair<Int, Int> {
        val importedDb = File(tempDir, "sessions/sessions.db")
        if (!importedDb.exists()) return Pair(0, 0)

        val liveDb = configManager.sessionsDbFile()

        if (strategy == ImportStrategy.REPLACE) {
            if (liveDb.exists()) {
                liveDb.delete()
                File(liveDb.absolutePath + "-wal").delete()
                File(liveDb.absolutePath + "-shm").delete()
            }
            liveDb.parentFile?.mkdirs()
            importedDb.copyTo(liveDb)
            return countSessions(liveDb)
        }

        // APPEND: insert new sessions + their messages
        if (!liveDb.exists()) {
            liveDb.parentFile?.mkdirs()
            importedDb.copyTo(liveDb)
            return countSessions(liveDb)
        }

        return appendSessions(importedDb, liveDb)
    }

    private fun appendSessions(importedDb: File, liveDb: File): Pair<Int, Int> {
        val importedConn = android.database.sqlite.SQLiteDatabase.openDatabase(
            importedDb.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READONLY,
        )
        val liveConn = android.database.sqlite.SQLiteDatabase.openDatabase(
            liveDb.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READWRITE,
        )

        var insertedSessions = 0
        var insertedMessages = 0
        liveConn.beginTransaction()
        try {
            // Insert sessions (skip existing by session_key)
            val sessionCursor = importedConn.rawQuery(
                "SELECT session_key, name, state, turn_id, turn_started_at, created_at, last_activity FROM sessions",
                null,
            )
            sessionCursor.use {
                while (it.moveToNext()) {
                    val sessionKey = it.getString(0)
                    val exists = liveConn.rawQuery("SELECT 1 FROM sessions WHERE session_key = ?", arrayOf(sessionKey)).use { c ->
                        c.moveToFirst()
                    }
                    if (!exists) {
                        liveConn.execSQL(
                            "INSERT INTO sessions (session_key, name, state, turn_id, turn_started_at, created_at, last_activity) VALUES (?, ?, ?, ?, ?, ?, ?)",
                            arrayOf(
                                sessionKey, it.getString(1), it.getString(2), it.getString(3),
                                it.getString(4), it.getString(5), it.getString(6),
                            ),
                        )
                        insertedSessions++
                    }
                }
            }

            // Insert messages for sessions that exist in both DBs
            val msgCursor = importedConn.rawQuery(
                "SELECT session_key, role, content, created_at FROM messages",
                null,
            )
            msgCursor.use {
                while (it.moveToNext()) {
                    val sessionKey = it.getString(0)
                    // Only insert messages for sessions that are now present in the live DB
                    val sessionExists = liveConn.rawQuery("SELECT 1 FROM sessions WHERE session_key = ?", arrayOf(sessionKey)).use { c ->
                        c.moveToFirst()
                    }
                    if (sessionExists) {
                        liveConn.execSQL(
                            "INSERT INTO messages (session_key, role, content, created_at) VALUES (?, ?, ?, ?)",
                            arrayOf(sessionKey, it.getString(1), it.getString(2), it.getString(3)),
                        )
                        insertedMessages++
                    }
                }
            }
            liveConn.setTransactionSuccessful()
        } finally {
            liveConn.endTransaction()
            importedConn.close()
            liveConn.close()
        }
        return Pair(insertedSessions, insertedMessages)
    }

    private fun countSessions(dbFile: File): Pair<Int, Int> {
        if (!dbFile.exists()) return Pair(0, 0)
        val db = android.database.sqlite.SQLiteDatabase.openDatabase(
            dbFile.absolutePath, null,
            android.database.sqlite.SQLiteDatabase.OPEN_READONLY,
        )
        val sessions = db.rawQuery("SELECT COUNT(*) FROM sessions", null).use { c ->
            if (c.moveToFirst()) c.getInt(0) else 0
        }
        val messages = db.rawQuery("SELECT COUNT(*) FROM messages", null).use { c ->
            if (c.moveToFirst()) c.getInt(0) else 0
        }
        db.close()
        return Pair(sessions, messages)
    }

    private suspend fun importSkills(tempDir: File, strategy: ImportStrategy): Int {
        val importedSkillsDir = File(tempDir, "skills")
        if (!importedSkillsDir.exists()) return 0

        val localSkillsDir = configManager.skillsDir()

        if (strategy == ImportStrategy.REPLACE) {
            // Delete all local skills
            if (localSkillsDir.exists()) {
                localSkillsDir.deleteRecursively()
            }
            localSkillsDir.mkdirs()
        } else {
            localSkillsDir.mkdirs()
        }

        var count = 0
        for (skillDir in importedSkillsDir.listFiles()?.filter { it.isDirectory } ?: emptyList()) {
            val target = File(localSkillsDir, skillDir.name)
            skillDir.copyRecursively(target, overwrite = true)
            count++
        }

        // Reload skills in gateway if running
        try {
            if (ClawSeedAndroid.isInitialized) {
                ClawSeedAndroid.gatewayClient().reloadSkills()
            }
        } catch (_: Exception) {
            // Gateway may not be running, ignore
        }

        return count
    }

    private suspend fun importUserProfile(
        tempDir: File,
        strategy: ImportStrategy,
    ): UserProfileImportResult {
        val profileFile = File(tempDir, UserProfileArchive.ENTRY_NAME)
        require(profileFile.exists()) { "Profile archive is missing ${UserProfileArchive.ENTRY_NAME}" }
        val profile = UserProfileArchive.decode(profileFile.readText())
        val sdkStrategy = when (strategy) {
            ImportStrategy.REPLACE -> SdkProfileImportStrategy.REPLACE
            ImportStrategy.MERGE -> SdkProfileImportStrategy.MERGE
            ImportStrategy.APPEND -> SdkProfileImportStrategy.APPEND
        }
        return ClawSeedAndroid.gatewayClient()
            .importUserProfile(profile.items.map(UserProfileImportItem::from), sdkStrategy)
            .getOrThrow()
    }

    private suspend fun importPersonality(tempDir: File): Int {
        val importedDir = File(tempDir, "personality")
        if (!importedDir.exists()) return 0

        val localDir = configManager.personalityDir()
        localDir.mkdirs()

        val files = importedDir.listFiles()?.filter { it.isFile } ?: emptyList()
        for (file in files) {
            val target = File(localDir, file.name)
            file.copyTo(target, overwrite = true)
        }

        // If gateway is running, try to update via API for immediate effect
        try {
            if (ClawSeedAndroid.isInitialized) {
                val client = ClawSeedAndroid.gatewayClient()
                val filesMap = files.associate { it.name to it.readText() }
                client.updatePersonality(filesMap)
            }
        } catch (_: Exception) {
            // Gateway may not be running, files written directly will work on restart
        }

        return files.size
    }

    /**
     * Re-register custom workspaces restored from an archive. Persona
     * workspaces are re-registered by the gateway itself; custom ones only
     * exist in `gateway/workspaces.json`, which is intentionally not restored
     * (it contains absolute paths from the source device). Registration is
     * best effort: an unavailable gateway or rejected path becomes a warning.
     */
    private suspend fun registerRestoredWorkspaces(
        custom: List<WorkspaceArchive.Custom>,
        warnings: MutableList<String>,
    ) {
        if (custom.isEmpty()) return
        if (!ClawSeedAndroid.isInitialized) {
            warnings.add(
                context.getString(R.string.data_import_workspace_register_unavailable, custom.size),
            )
            return
        }
        val client = ClawSeedAndroid.gatewayClient()
        for (workspace in custom) {
            client.createWorkspace(workspace.path.absolutePath, workspace.title)
                .onFailure { e ->
                    warnings.add(
                        context.getString(
                            R.string.data_import_workspace_register_failed,
                            workspace.title ?: workspace.path.name,
                            e.message ?: "",
                        ),
                    )
                }
        }
    }

    // --- Helpers --------------------------------------------------------

    private fun addDirectoryToZip(zipOut: ZipOutputStream, dir: File, prefix: String) {
        val files = dir.listFiles()
        if (files != null) {
            for (file in files) {
                if (file.isDirectory) {
                    addDirectoryToZip(zipOut, file, "$prefix/${file.name}")
                } else {
                    ArchiveFiles.addFileToZip(zipOut, file, "$prefix/${file.name}")
                }
            }
        }
    }

    /** Serializes a preferences map with type discriminators to JSON. */
    private fun serializePreferencesMap(prefs: Map<String, Map<String, Any?>>): String {
        val obj = org.json.JSONObject()
        for ((key, entry) in prefs) {
            val type = entry["type"] as? String ?: "string"
            val value = entry["value"]
            val entryObj = org.json.JSONObject()
            entryObj.put("type", type)
            when (type) {
                "string" -> entryObj.put("value", value as? String ?: "")
                "boolean" -> entryObj.put("value", value as? Boolean ?: false)
                "long", "int" -> entryObj.put("value", value as? Number ?: 0)
                "float" -> entryObj.put("value", value as? Number ?: 0.0)
                else -> entryObj.put("value", value?.toString() ?: "")
            }
            obj.put(key, entryObj)
        }
        return obj.toString(2)
    }

    /** Deserializes a preferences map from JSON. */
    private fun deserializePreferencesMap(jsonStr: String): Map<String, Map<String, Any?>> {
        return deserializePreferencesObject(jsonStr).getOrElse {
            val withoutTrailingCommas = removeTrailingJsonCommas(jsonStr)
            deserializePreferencesObject(withoutTrailingCommas).getOrElse {
                deserializePreferencesObject(
                    removeMalformedSensitivePreferenceLines(withoutTrailingCommas),
                ).getOrThrow()
            }
        }
    }

    private fun deserializePreferencesObject(jsonStr: String): Result<Map<String, Map<String, Any?>>> = runCatching {
        val result = mutableMapOf<String, Map<String, Any?>>()
        val obj = org.json.JSONObject(jsonStr)
        for (key in obj.keys()) {
            val entry = obj.getJSONObject(key)
            val type = entry.getString("type")
            val value = when (type) {
                "string" -> entry.getString("value")
                "boolean" -> entry.getBoolean("value")
                "long" -> entry.getLong("value")
                "int" -> entry.getInt("value")
                "float" -> entry.getDouble("value")
                else -> entry.getString("value")
            }
            result[key] = mapOf("type" to type, "value" to value)
        }
        result
    }

    private fun removeMalformedSensitivePreferenceLines(jsonStr: String): String {
        return jsonStr.lineSequence()
            .filterNot { line ->
                val trimmed = line.trimStart()
                trimmed.startsWith("\"provider_api_keys\"") ||
                    trimmed.startsWith("\"bearer_token\"")
            }
            .joinToString("\n")
            .let(::removeTrailingJsonCommas)
    }

    private fun removeTrailingJsonCommas(jsonStr: String): String =
        jsonStr.replace(Regex(",\\s*([}\\]])"), "$1")

    private fun webDavTempDir(): File = File(context.cacheDir, "clawseed-webdav").apply {
        mkdirs()
    }

    companion object {
        private val archiveLock = Mutex()
        private const val TAG = "DataTransferManager"
    }
}
