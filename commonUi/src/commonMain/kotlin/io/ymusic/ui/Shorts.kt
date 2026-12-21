package io.ymusic.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.ymusic.dynamicengine.yt.YtFeedItem
import io.ymusic.dynamicengine.yt.extractChannelDetail
import io.ymusic.player.isEnded
import io.ymusic.player.isPlaying
import io.ymusic.ui.resources.Res
import io.ymusic.ui.resources.cd_close
import io.ymusic.ui.resources.cd_next
import io.ymusic.ui.resources.cd_pause
import io.ymusic.ui.resources.cd_play
import io.ymusic.ui.resources.cd_previous
import io.ymusic.ui.resources.cd_share
import io.ymusic.ui.resources.playback_failed
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withTimeoutOrNull
import org.jetbrains.compose.resources.stringResource

private val shade = Brush.verticalGradient(listOf(Color.Transparent, Color.Transparent, Color(0xEE09050A)))
private val glass = Color(0x990B090E)

@Composable
internal fun CrimsonVideoCard(item: YtFeedItem, actions: ItemActions, modifier: Modifier, onPlay: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val scale = animateFloatAsState(if (pressed) 0.97f else 1f)
    val shape = RoundedCornerShape(20.dp)
    Column(
        modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 9.dp)
            .graphicsLayer {
                scaleX = scale.value
                scaleY = scale.value
            }
            .clip(shape)
            .background(Brush.verticalGradient(listOf(Color(0xFF3B101E), Color(0xFF171216))))
            .clickable(interactionSource = source, indication = null, onClick = onPlay),
    ) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f)) {
            ThumbImage(item.thumbs, shape)
            Badges(item, Modifier.align(Alignment.BottomEnd).padding(10.dp), 12, 16.dp)
            WatchedBar(item, Modifier.align(Alignment.BottomCenter))
        }
        Row(Modifier.fillMaxWidth().padding(start = 15.dp, top = 10.dp, bottom = 14.dp)) {
            Column(Modifier.weight(1f)) {
                Text(item.title, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 17.sp, maxLines = 3, overflow = TextOverflow.Ellipsis)
                val meta = listOfNotNull(item.subtitleLine1 ?: item.channelTitle, item.subtitleLine2).joinToString(" · ")
                if (meta.isNotEmpty()) Text(meta, Modifier.padding(top = 4.dp), color = Color(0xFFCEBEC5), fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            MoreMenu(actions, hitSize = 48.dp)
        }
    }
}

@Composable
internal fun rememberShorts(pager: Pager, coordinator: PlaybackCoordinator): List<YtFeedItem> {
    val state by pager.state.collectAsStateWithLifecycle()
    val channels = remember(state) {
        val items = (state as? Pager.State.Ready)?.sections.orEmpty().flatMap { it.items }
        if (items.any { it.url == "/shorts/" + it.id }) {
            emptyList()
        } else {
            items.mapNotNull { it.channelId ?: it.channelUrl?.removePrefix("/channel/")?.substringBefore('?') }
                .filter { it.startsWith("UC") && it.length == 24 }.distinct().take(3)
        }
    }
    var reels by remember(channels) { mutableStateOf(emptyList<YtFeedItem>()) }
    LaunchedEffect(channels) {
        reels = coroutineScope {
            channels.map { channel ->
                async {
                    try {
                        withTimeoutOrNull(12000) {
                            val engine = coordinator.graph.engines
                            val path = "/channel/$channel/shorts"
                            val home = engine.extractChannelDetail(path)
                            val tab = home.pageTabs.mapNotNull { it.url }
                                .firstOrNull { it.substringBefore('?') == path && it.contains("params=") }
                            val page = if (tab == null) home else engine.extractChannelDetail(tab)
                            page.sections.flatMap { it.items }
                                .filter { it.kind == YtFeedItem.KIND_VIDEO && it.url == "/shorts/" + it.id }
                                .take(6)
                        }.orEmpty()
                    } catch (cancel: CancellationException) {
                        throw cancel
                    } catch (_: Exception) {
                        emptyList()
                    }
                }
            }.awaitAll().flatten().distinctBy { it.id }
        }
    }
    return reels
}

@Composable
internal fun ShortsShelf(items: List<YtFeedItem>, coordinator: PlaybackCoordinator) {
    val shape = RoundedCornerShape(18.dp)
    LazyRow(contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        itemsIndexed(items) { index, item ->
            Box(
                Modifier.size(152.dp, 270.dp).clip(shape).background(Color(0xFF241820))
                    .clickable { coordinator.shorts(items, index) },
            ) {
                ThumbImage(item.thumbs, shape)
                Box(Modifier.fillMaxSize().background(shade))
                Text(
                    item.title,
                    Modifier.align(Alignment.BottomStart).padding(12.dp),
                    color = Color.White,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
internal fun ShortsViewer(coordinator: PlaybackCoordinator, onClose: () -> Unit) {
    val player = coordinator.player
    val queue by player.queue.collectAsStateWithLifecycle()
    val status by player.status.collectAsStateWithLifecycle()
    val progress = player.progress.collectAsStateWithLifecycle()
    val current = queue.currentItem ?: return
    val index = queue.currentIndex
    val share = LocalShareYoutube.current
    val id = current.videoId
    var drag by remember(index) { mutableFloatStateOf(0f) }
    val shift = animateFloatAsState(drag * 0.24f)
    val playing = status.showsPause()
    val playLabel = stringResource(if (playing) Res.string.cd_pause else Res.string.cd_play)
    val tint by animateColorAsState(if (playing) glass else Color(0xFFDC1742))
    KeepScreenOn(status.state.isPlaying() && !status.state.isEnded())
    fun step(delta: Int) {
        val next = index + delta
        if (next in queue.items.indices && player.queue.value.queueId == queue.queueId) player.playAt(next)
    }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        PlayerSurfaceHole(player, coordinator.graph.playerSurface, current.displayThumbnailUrl, Modifier.fillMaxSize(), settings = coordinator.graph.settings)
        Box(
            Modifier.fillMaxSize().background(shade)
                .pointerInput(index, queue.items.size) {
                    detectVerticalDragGestures(
                        onDragCancel = { drag = 0f },
                        onDragEnd = {
                            if (kotlin.math.abs(drag) >= 64.dp.toPx()) step(if (drag < 0) 1 else -1)
                            drag = 0f
                        },
                    ) { change, distance ->
                        change.consume()
                        drag = (drag + distance).coerceIn(-size.height * 0.5f, size.height * 0.5f)
                    }
                }.clickable(onClickLabel = playLabel) { player.togglePlay() },
        )
        BufferingIndicator(status)
        if (status.error != null) {
            Text(stringResource(Res.string.playback_failed, status.error?.code.orEmpty()), Modifier.align(Alignment.Center).background(glass).padding(12.dp), color = Color.White)
        }
        Row(
            Modifier.statusBarsPadding().padding(12.dp).background(glass, CircleShape),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onClose) { Icon(Icons.Outlined.Close, stringResource(Res.string.cd_close), tint = Color.White) }
            Text("${index + 1} / ${queue.items.size}", Modifier.padding(end = 16.dp), color = Color.White)
        }
        Column(
            Modifier.align(Alignment.CenterEnd).padding(end = 12.dp).background(glass, CircleShape),
        ) {
            IconButton(onClick = { step(-1) }, enabled = index > 0) {
                Icon(Icons.Default.KeyboardArrowUp, stringResource(Res.string.cd_previous), tint = if (index > 0) Color.White else Color.Gray)
            }
            IconButton(onClick = { player.togglePlay() }, modifier = Modifier.background(tint, CircleShape)) {
                Icon(if (playing) Icons.Default.Pause else Icons.Default.PlayArrow, playLabel, tint = Color.White)
            }
            if (share != null && id != null) {
                IconButton(onClick = { share(YtFeedItem.KIND_VIDEO, id) }) {
                    Icon(Icons.Outlined.Share, stringResource(Res.string.cd_share), tint = Color.White)
                }
            }
            IconButton(onClick = { step(1) }, enabled = index < queue.items.lastIndex) {
                Icon(Icons.Default.KeyboardArrowDown, stringResource(Res.string.cd_next), tint = if (index < queue.items.lastIndex) Color.White else Color.Gray)
            }
        }
        Column(Modifier.align(Alignment.BottomStart).navigationBarsPadding().padding(18.dp)) {
            AnimatedContent(
                index to current.displayTitle,
                Modifier.graphicsLayer { translationY = shift.value },
                transitionSpec = {
                    val sign = if (targetState.first > initialState.first) 1 else -1
                    (slideInVertically { it * sign } + fadeIn()) togetherWith (slideOutVertically { -it * sign } + fadeOut())
                },
            ) { (_, title) ->
                Text(title, Modifier.padding(bottom = 16.dp), color = Color.White, fontSize = 19.sp, fontWeight = FontWeight.Bold, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            LinearProgressIndicator(
                progress = {
                    val p = progress.value
                    if (p.durationMs > 0) (p.positionMs.toFloat() / p.durationMs).coerceIn(0f, 1f) else 0f
                },
                modifier = Modifier.fillMaxWidth(),
                color = Color(0xFFFF2350),
                trackColor = Color.White.copy(alpha = 0.3f),
            )
        }
    }
}
