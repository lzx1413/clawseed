package dev.clawseed.demo.ui.settings

import android.content.Context
import android.content.Intent
import android.net.Uri
import dev.clawseed.sdk.embedded.GatewayConfigManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.FormBody
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.math.BigInteger
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.KeyFactory
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.spec.RSAPublicKeySpec
import java.util.Base64
import java.util.UUID

internal object ChatGptSignIn {
    const val PROFILE = "chatgpt-subscription"
    const val API = "https://api.openai.com/v1"
    private const val ISSUER = "https://auth.openai.com"
    private val http = OkHttpClient.Builder().followRedirects(false).build()
    private val base64 = Base64.getUrlEncoder().withoutPadding()
    private fun random() = ByteArray(32).also(SecureRandom()::nextBytes).let(base64::encodeToString)
    private fun json(request: Request): JSONObject = http.newCall(request).execute().use {
        check(it.isSuccessful) { "OpenAI HTTP ${it.code}" }
        JSONObject(requireNotNull(it.body).string())
    }

    private fun jsonGet(url: String) = json(Request.Builder().url(url).build())

    private fun verifyIdentity(token: String, clientId: String, nonce: String): JSONObject {
        val parts = token.split('.')
        require(parts.size == 3)
        val decode = Base64.getUrlDecoder()
        val header = JSONObject(String(decode.decode(parts[0]), Charsets.UTF_8))
        require(header.getString("alg") == "RS256")
        val discovery = jsonGet("$ISSUER/.well-known/openid-configuration")
        require(discovery.getString("issuer") == ISSUER)
        val jwksUrl = Uri.parse(discovery.getString("jwks_uri"))
        require(jwksUrl.scheme == "https")
        val keys = jsonGet(jwksUrl.toString()).getJSONArray("keys")
        val jwk = (0 until keys.length()).map(keys::getJSONObject).first {
            it.optString("kid") == header.getString("kid") && it.optString("kty") == "RSA"
        }
        val key = KeyFactory.getInstance("RSA").generatePublic(RSAPublicKeySpec(
            BigInteger(1, decode.decode(jwk.getString("n"))), BigInteger(1, decode.decode(jwk.getString("e")))))
        val signature = Signature.getInstance("SHA256withRSA")
        signature.initVerify(key)
        signature.update("${parts[0]}.${parts[1]}".toByteArray(Charsets.US_ASCII))
        require(signature.verify(decode.decode(parts[2]))) { "Invalid ID token signature" }
        val claims = JSONObject(String(decode.decode(parts[1]), Charsets.UTF_8))
        val audiences = when (val aud = claims.get("aud")) {
            is JSONArray -> List(aud.length(), aud::getString)
            else -> listOf(aud.toString())
        }
        require(claims.getString("iss") == ISSUER && clientId in audiences &&
            (audiences.size == 1 || claims.optString("azp") == clientId) &&
            claims.getString("nonce") == nonce && claims.getLong("exp") > System.currentTimeMillis() / 1000 &&
            claims.getString("sub").isNotBlank()) { "Invalid ChatGPT identity" }
        return claims
    }

    private fun directory(context: Context) = File(GatewayConfigManager(context).configDir(), "chatgpt")

    fun signedIn(context: Context): Boolean = File(directory(context), "active").isFile

    fun signOut(context: Context) {
        val dir = directory(context)
        val active = File(dir, "active")
        if (active.exists()) {
            val id = UUID.fromString(active.readText().trim())
            Files.delete(active.toPath())
            Files.deleteIfExists(File(dir, id.toString()).toPath())
        }
    }

    suspend fun login(context: Context) = withContext(Dispatchers.IO) {
        val dir = directory(context).also { it.mkdirs() }
        val prefs = context.getSharedPreferences("chatgpt_registration", Context.MODE_PRIVATE)
        val host = prefs.getString("host", null) ?: "urn:uuid:${UUID.randomUUID()}".also {
            check(prefs.edit().putString("host", it).commit())
        }
        val state = random()
        val nonce = random()
        val verifier = random()
        val digest = MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray(Charsets.US_ASCII))
        val server = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val redirect = "http://127.0.0.1:${server.localPort}/auth/callback"
        val callback = server.use {
            val auth = Uri.parse("$ISSUER/api/accounts/authorize").buildUpon()
            mapOf("client_id" to "dynamic_agent_client", "agent_name_hint" to "ClawSeed",
                "ext_agent_host_id" to host, "response_type" to "code", "redirect_uri" to redirect,
                "scope" to "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
                "resource" to API, "state" to state, "nonce" to nonce, "code_challenge_method" to "S256",
                "code_challenge" to base64.encodeToString(digest)).forEach { (k,v) -> auth.appendQueryParameter(k,v) }
            withContext(Dispatchers.Main) {
                context.startActivity(Intent(Intent.ACTION_VIEW, auth.build()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            val deadline = android.os.SystemClock.elapsedRealtime() + 180_000
            var result: Uri? = null
            while (result == null) {
                val remaining = deadline - android.os.SystemClock.elapsedRealtime()
                check(remaining > 0) { "Sign-in timed out" }
                server.soTimeout = remaining.toInt()
                server.accept().use { socket ->
                    socket.soTimeout = 3000
                    val input = socket.getInputStream()
                    val line = StringBuilder()
                    while (line.length < 8192) {
                        val char = input.read()
                        if (char < 0 || char == 10) break
                        line.append(char.toChar())
                    }
                    val target = line.toString().substringAfter("GET ", "").substringBefore(' ')
                    val uri = Uri.parse(target)
                    val matches = uri.path == "/auth/callback" && uri.getQueryParameter("state") == state
                    if (matches) result = uri
                    val status = if (matches) "200 OK" else "400 Bad Request"
                    socket.getOutputStream().write("HTTP/1.1 $status\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".toByteArray())
                }
            }
            requireNotNull(result)
        }
        require(callback.getQueryParameter("error") == null) { "ChatGPT sign-in was declined" }
        val clientId = requireNotNull(callback.getQueryParameter("client_id"))
        require(clientId.isNotBlank() && clientId != "dynamic_agent_client")
        val form = FormBody.Builder().add("client_id",clientId).add("grant_type","authorization_code")
            .add("code",requireNotNull(callback.getQueryParameter("code"))).add("redirect_uri",redirect)
            .add("code_verifier",verifier).add("resource",API).build()
        val token = json(Request.Builder().url("$ISSUER/api/accounts/oauth/token").post(form).build())
        verifyIdentity(token.getString("id_token"), clientId, nonce)
        require("chatgpt.tokens.use.direct" in token.getString("scope").split(' ')) { "ChatGPT plan access was not granted" }
        val record = JSONObject().put("client_id",clientId).put("access_token",token.getString("access_token"))
            .put("refresh_token",token.getString("refresh_token"))
            .put("expires_at",System.currentTimeMillis()/1000 + token.getLong("expires_in"))
        val id = UUID.randomUUID().toString()
        File(dir,id).writeText(record.toString())
        val temporary = File.createTempFile("active-", ".tmp",dir)
        temporary.writeText(id)
        Files.move(temporary.toPath(), File(dir,"active").toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        Unit
    }
}
