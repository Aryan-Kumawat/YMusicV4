package io.ymusic.android

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.Base64
import io.ymusic.ui.BrowserEntry
import io.ymusic.ui.BrowserLibrary
import io.ymusic.ui.BrowserSnapshot
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import java.net.URL
import java.security.MessageDigest
import java.security.SecureRandom
import javax.net.ssl.HttpsURLConnection

internal class CrimsonAccount(private val app: YMusicApplication) : BrowserLibrary {
    private val origin = BuildConfig.CRIMSON_ORIGIN
    private var proof: String? = null
    private var generation = 0
    override val state = MutableStateFlow(BrowserSnapshot(configured = origin.isNotEmpty()))

    override fun clear() {
        generation++
        proof = null
        state.value = BrowserSnapshot(configured = origin.isNotEmpty())
    }

    private fun encode(bytes: ByteArray) = Base64.encodeToString(bytes, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)

    override fun launch() {
        if (origin.isEmpty()) return
        clear()
        val key = encode(ByteArray(32).also { SecureRandom().nextBytes(it) })
        proof = key
        val challenge = encode(MessageDigest.getInstance("SHA-256").digest(key.toByteArray()))
        val url = Uri.parse("$origin/start?challenge=$challenge")
        try {
            app.startActivity(Intent(Intent.ACTION_VIEW, url).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: android.content.ActivityNotFoundException) {
            proof = null
            state.value = BrowserSnapshot(failed = true)
        }
    }

    fun finish(ticket: String) {
        val key = proof ?: return
        val attempt = generation
        if (state.value.loading || !Regex("[a-zA-Z0-9_-]{43}").matches(ticket)) return
        state.value = BrowserSnapshot(loading = true)
        app.appScope.launch {
            val snapshot = try {
                BrowserSnapshot(entries = withContext(Dispatchers.IO) { load(ticket, key) })
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                BrowserSnapshot(failed = true)
            }
            if (generation == attempt) {
                if (!snapshot.failed) proof = null
                state.value = snapshot
            }
        }
    }

    private fun load(ticket: String, key: String): List<BrowserEntry> {
        val connection = URL("$origin/library").openConnection() as HttpsURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 10000
            connection.readTimeout = 45000
            connection.requestMethod = "POST"
            connection.setRequestProperty("X-Proof", key)
            connection.setRequestProperty("X-Ticket", ticket)
            connection.doOutput = true
            connection.outputStream.close()
            check(connection.responseCode == 200)
            val rows = JSONArray(connection.inputStream.bufferedReader().use { it.readText() })
            return List(rows.length()) { i ->
                val row = rows.getJSONObject(i)
                val id = row.getString("id")
                require(Regex("[A-Za-z0-9_-]+").matches(id))
                BrowserEntry(id, row.getString("title"), row.getBoolean("channel"))
            }
        } finally {
            connection.disconnect()
        }
    }
}

class BrowserReturnActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = intent.data
        if (uri?.scheme == "ymusic-crimson" && uri.host == "signin" && uri.path == "/finish") {
            (application as YMusicApplication).crimsonAccount.finish(uri.getQueryParameter("ticket").orEmpty())
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP))
        }
        finish()
    }
}
