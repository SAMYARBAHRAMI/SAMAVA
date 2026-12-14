package io.github.samyarbahrami.samava

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews

/**
 * Home-screen widget (framework AppWidget + RemoteViews, zero
 * dependencies): last/current track title + artist and
 * previous / play-pause / next.
 *
 * Chosen over a Quick Settings tile: Android already surfaces the
 * MediaSession in Quick Settings while music plays, and a tile is a
 * single tap target with no track info; the widget works before
 * playback starts and shows what will play. Updates are push-only
 * (updatePeriodMillis=0) from PlaybackService state changes, and
 * [updateAll] is a no-op when no widget is placed, so it costs
 * nothing for users who never add one.
 *
 * State comes from [Store] (last track + widgetPlaying/Waiting) so the
 * widget renders correctly while the playback process is dead.
 * Transport taps start PlaybackService as a foreground service via
 * PendingIntent — a widget tap is a user interaction, so this is
 * exempt from background-FGS restrictions, and the service restores
 * the last track paused in onCreate before handling the action.
 * With nothing ever played, every tap just opens the app instead of
 * starting an empty foreground service.
 */
class SamavaWidget : AppWidgetProvider() {

    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
    ) {
        appWidgetIds.forEach { id -> updateOne(context, appWidgetManager, id) }
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetId: Int,
        newOptions: Bundle?,
    ) {
        // Same layout at every size (dp/sp, ellipsized text); just
        // re-render so a resize never leaves a stale frame.
        updateOne(context, appWidgetManager, appWidgetId)
    }

    companion object {
        /**
         * Refresh every placed widget; no-op when none is placed.
         * The live service passes its current track/state directly:
         * the persisted last track can lag a track change that has
         * not started yet (e.g. audio-focus refusal), and the widget
         * must never show a different song than the notification.
         */
        fun updateAll(
            context: Context,
            currentTrack: Track? = null,
            currentPlaying: Boolean? = null,
            // Null: caller does not know (widget placed/resized,
            // language toggle) — fall back to the persisted flag
            // instead of clearing a live wait to plain paused.
            currentWaiting: Boolean? = null,
        ): Boolean {
            // Pass 19: the widget is an auxiliary surface — an
            // AppWidgetManager IPC failure (launcher/host process
            // dying, RemoteViews rejected) must never crash the
            // caller. That included PlaybackService.onDestroy,
            // where a throw here skipped releasing the player,
            // effects and session, and the debounced widget push
            // on the main handler during playback. False lets the
            // service clear its dedupe key so the next state
            // change retries instead of leaving a stale widget.
            return try {
                val manager = AppWidgetManager.getInstance(context)
                val ids = manager.getAppWidgetIds(
                    ComponentName(context, SamavaWidget::class.java),
                )
                if (ids.isEmpty()) return true
                var allOk = true
                ids.forEach { id ->
                    if (!updateOne(
                            context, manager, id,
                            currentTrack, currentPlaying, currentWaiting,
                        )
                    ) {
                        allOk = false
                    }
                }
                allOk
            } catch (_: Throwable) {
                // Pass 20: an Error from the widget host IPC must
                // not crash onUpdate / the service either.
                false
            }
        }

        private fun updateOne(
            context: Context,
            manager: AppWidgetManager,
            id: Int,
            currentTrack: Track? = null,
            currentPlaying: Boolean? = null,
            currentWaiting: Boolean? = null,
        ): Boolean = try {
            // Per-widget guard (pass 19): one stale widget id must
            // not block the others, and onUpdate/resize callbacks
            // get the same protection as updateAll.
            val store = Store(context)
            val str = Strings(store.language == "fa")
            val track = currentTrack ?: store.lastTrack()
            val playing = track != null && (currentPlaying ?: store.widgetPlaying)
            val waiting = track != null && (currentWaiting ?: store.widgetWaiting)
            val views = RemoteViews(
                context.packageName,
                if (str.fa) R.layout.widget_samava_rtl else R.layout.widget_samava,
            )
            views.setTextViewText(
                R.id.widget_title,
                track?.let { str.displayTitle(it.title) } ?: str.pickSong,
            )
            views.setTextViewText(
                R.id.widget_artist,
                // Waiting for audio focus: say so instead of looking
                // plain paused; the button already reads Pause (tap
                // cancels the wait) via currentPlaying.
                if (waiting) str.waitingForAudio
                else track?.artist?.takeIf { it.isNotBlank() }
                    ?: track?.album?.takeIf { it.isNotBlank() }
                    ?: str.musicStays,
            )
            views.setImageViewResource(
                R.id.widget_play_pause,
                if (playing) R.drawable.ic_pause else R.drawable.ic_play,
            )
            views.setContentDescription(
                R.id.widget_play_pause, if (playing) str.pause else str.play,
            )
            views.setContentDescription(R.id.widget_prev, str.previous)
            views.setContentDescription(R.id.widget_next, str.next)
            // Fit the placed size: at minimum resize width the
            // buttons would squeeze the title to a few dp, and a
            // short widget clips the artist line (LibraryLogic
            // decides, unit-tested; options are in dp).
            val options = manager.getAppWidgetOptions(id)
            // Pass 23: AppWidget options carry the portrait size
            // as (minWidth, maxHeight) and the landscape size as
            // (maxWidth, minHeight). Reading min/min always
            // under-measured a landscape widget, hiding prev/next
            // and the artist line on a widget wide/tall enough
            // for both.
            val landscape = context.resources.configuration.orientation ==
                android.content.res.Configuration.ORIENTATION_LANDSCAPE
            val layout = LibraryLogic.widgetLayout(
                options?.getInt(
                    if (landscape) {
                        AppWidgetManager.OPTION_APPWIDGET_MAX_WIDTH
                    } else {
                        AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH
                    },
                    0,
                ) ?: 0,
                options?.getInt(
                    if (landscape) {
                        AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT
                    } else {
                        AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT
                    },
                    0,
                ) ?: 0,
            )
            val prevNextVisibility =
                if (layout.showPrevNext) View.VISIBLE else View.GONE
            views.setViewVisibility(R.id.widget_prev, prevNextVisibility)
            views.setViewVisibility(R.id.widget_next, prevNextVisibility)
            views.setViewVisibility(
                R.id.widget_artist,
                if (layout.showArtist) View.VISIBLE else View.GONE,
            )

            val openApp = PendingIntent.getActivity(
                context, 20,
                Intent(context, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            views.setOnClickPendingIntent(R.id.widget_root, openApp)
            if (track == null) {
                views.setOnClickPendingIntent(R.id.widget_prev, openApp)
                views.setOnClickPendingIntent(R.id.widget_play_pause, openApp)
                views.setOnClickPendingIntent(R.id.widget_next, openApp)
            } else {
                views.setOnClickPendingIntent(
                    R.id.widget_prev,
                    serviceIntent(context, PlaybackService.ACTION_PREV, 21),
                )
                views.setOnClickPendingIntent(
                    R.id.widget_play_pause,
                    serviceIntent(context, PlaybackService.ACTION_PLAY_PAUSE, 22),
                )
                views.setOnClickPendingIntent(
                    R.id.widget_next,
                    serviceIntent(context, PlaybackService.ACTION_NEXT, 23),
                )
            }
            manager.updateAppWidget(id, views)
            true
        } catch (_: Throwable) {
            false
        }

        private fun serviceIntent(
            context: Context,
            action: String,
            requestCode: Int,
        ): PendingIntent {
            val intent = Intent(context, PlaybackService::class.java).setAction(action)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            return if (Build.VERSION.SDK_INT >= 26) {
                PendingIntent.getForegroundService(context, requestCode, intent, flags)
            } else {
                PendingIntent.getService(context, requestCode, intent, flags)
            }
        }
    }
}
