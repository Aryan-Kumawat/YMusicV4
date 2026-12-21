package io.ymusic.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.ymusic.dynamicengine.yt.YtFeedItem
import io.ymusic.ui.resources.Res
import io.ymusic.ui.resources.account_sign_out
import io.ymusic.ui.resources.account_subscriptions
import io.ymusic.ui.resources.browser_config
import io.ymusic.ui.resources.browser_empty
import io.ymusic.ui.resources.browser_intro
import io.ymusic.ui.resources.library_tab_playlists
import io.ymusic.ui.resources.retry
import io.ymusic.ui.resources.signin_button
import kotlinx.coroutines.flow.StateFlow
import org.jetbrains.compose.resources.stringResource

data class BrowserEntry(val id: String, val title: String, val channel: Boolean)

data class BrowserSnapshot(
    val configured: Boolean = true,
    val loading: Boolean = false,
    val failed: Boolean = false,
    val entries: List<BrowserEntry>? = null,
)

interface BrowserLibrary {
    val state: StateFlow<BrowserSnapshot>
    fun launch()
    fun clear()
}

@Composable
internal fun BrowserCollection(library: BrowserLibrary, open: ((YtFeedItem) -> Unit)?, playlistsOnly: Boolean = false) {
    val state by library.state.collectAsStateWithLifecycle()
    val entries = state.entries
    if (entries == null) {
        Column(
            Modifier.fillMaxSize().padding(28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(18.dp, Alignment.CenterVertically),
        ) {
            if (state.loading) {
                CircularProgressIndicator()
            } else {
                Text(stringResource(if (state.configured) Res.string.browser_intro else Res.string.browser_config))
                if (state.configured) {
                    Button(onClick = library::launch) {
                        Text(stringResource(if (state.failed) Res.string.retry else Res.string.signin_button))
                    }
                }
            }
        }
        return
    }
    val groups = remember(entries, playlistsOnly) { entries.filterNot { playlistsOnly && it.channel }.groupBy { it.channel } }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(18.dp)) {
        item { TextButton(onClick = library::clear) { Text(stringResource(Res.string.account_sign_out)) } }
        if (groups.isEmpty()) item { Text(stringResource(Res.string.browser_empty)) }
        groups.forEach { (channel, rows) ->
            item {
                Text(
                    stringResource(if (channel) Res.string.account_subscriptions else Res.string.library_tab_playlists),
                    Modifier.padding(vertical = 12.dp),
                    fontWeight = FontWeight.Bold,
                    color = DesignColors.Accent,
                )
            }
            items(rows) { row ->
                Text(
                    row.title,
                    Modifier.fillMaxWidth().clickable(enabled = open != null) {
                        val kind = if (channel) YtFeedItem.KIND_CHANNEL else YtFeedItem.KIND_PLAYLIST
                        val url = if (channel) "/channel/" + row.id else "/playlist?list=" + row.id
                        open?.invoke(YtFeedItem(kind, row.id, row.title, url = url))
                    }.padding(vertical = 16.dp),
                )
            }
        }
    }
}
