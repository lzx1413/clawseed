package dev.clawseed.demo.ui.chat.components

import android.content.Context
import androidx.media3.common.MediaItem
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import dev.clawseed.demo.ui.chat.MediaLocation

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal fun MediaLocation.player(context: Context): ExoPlayer {
    val http = DefaultHttpDataSource.Factory().setDefaultRequestProperties(headers)
    val data = DefaultDataSource.Factory(context, http)
    return ExoPlayer.Builder(context).build().apply {
        setMediaSource(ProgressiveMediaSource.Factory(data).createMediaSource(MediaItem.fromUri(uri)))
        prepare()
    }
}
