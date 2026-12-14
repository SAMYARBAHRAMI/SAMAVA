package io.github.samyarbahrami.samava

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.database.ContentObserver
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.text.Editable
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.ViewGroup
import android.widget.AdapterView
import android.widget.ArrayAdapter
import android.widget.BaseAdapter
import android.widget.Button
import android.widget.EditText
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.Spinner
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import java.util.Locale
import java.util.concurrent.Executors

/**
 * Samava Android UI (programmatic views, dependency-light, like the
 * PocketFX reference): All / Favorites / Playlists tabs with Playlists
 * always visible, live search, sort, MediaStore + SAF library, Now
 * Playing, Sound studio (EQ/Bass/Width/Reverb/Auto EQ + automatic
 * Spatial, no presets), EN/FA with RTL, GitHub button + attribution.
 */
class MainActivity : Activity(), PlaybackService.Listener {

    private lateinit var store: Store
    private lateinit var str: Strings
    private val executor = Executors.newSingleThreadExecutor()
    private val handler = Handler(Looper.getMainLooper())

    /**
     * Submit background work without ever crashing the caller
     * (pass 19): after onDestroy shut the executor down, a late
     * scan/pick/import/export submission threw
     * RejectedExecutionException on the main thread. False lets
     * the caller reset its in-flight state (e.g. `scanning`).
     */
    private fun submitBackground(task: () -> Unit): Boolean = try {
        executor.execute { task() }
        true
    } catch (_: Throwable) {
        false
    }
    // Pending error toast, cancelled the moment playback is actually
    // running: a stale error from an earlier attempt must never be
    // displayed over a track that is already playing (real-phone
    // screenshot: Snowman playing at 0:05 under "Could not play").
    private var pendingErrorToast: Runnable? = null

    private var service: PlaybackService? = null
    private var bound = false
    // A bindService() request is outstanding/held, connected or
    // not. `bound` alone leaked the binding (and this activity,
    // via the service listener) when the activity was destroyed
    // before onServiceConnected, or after onServiceDisconnected
    // (the binding itself survives a disconnect and reconnects).
    private var bindRequested = false

    private var library: List<Track> = emptyList()
    private var favorites: MutableSet<String> = mutableSetOf()
    private var playlists: MutableList<Playlist> = mutableListOf()
    private var tab = "all" // all | favorites | playlists
    private var openPlaylist: Playlist? = null
    private var query = ""
    private var searchText = ""
    private var scanning = false
    private var rescanPending = false
    private var filteredPlaylists: List<Playlist> = emptyList()
    private var hasPermission = false

    private lateinit var root: LinearLayout
    private lateinit var countLabel: TextView
    private lateinit var statusLabel: TextView
    private lateinit var listView: ListView
    private var sortSpinner: Spinner? = null
    private lateinit var nowTitle: TextView
    private lateinit var nowArtist: TextView
    private lateinit var coverView: CoverView
    // URI the cover view currently shows/loads, so refreshes do not
    // restart the probe or flicker back to the disc.
    private var coverUri: String? = null
    private var coverProbeRetry: Runnable? = null
    private lateinit var playButton: ImageButton
    private lateinit var seekBar: SeekBar
    private lateinit var timeLabel: TextView
    private lateinit var durationLabel: TextView
    // Cached URI index, rebuilt only when the library actually changes
    // (playlist views used to re-index the whole library per refresh).
    private var libraryByUri: Map<String, Track> = emptyMap()
    private lateinit var shuffleButton: ImageButton
    private lateinit var repeatButton: ImageButton
    private var seeking = false
    private var displayed: List<Track> = emptyList()
    // Pass 37: a queue, not one slot — a Shuffle/Repeat tap before
    // binding used to overwrite a queued track tap (Preparing…
    // toast, then nothing played). See PendingServiceActions.
    private val pendingServiceActions =
        PendingServiceActions<(PlaybackService) -> Unit>()
    private var trackAdapter: TrackAdapter? = null
    // Queue (up-next) dialog while open, refreshed on state changes
    // so auto-advance never leaves it showing a stale current track.
    private var queueDialog: AlertDialog? = null
    // Sound Studio dialog while open, tracked like the queue dialog
    // so a configuration change can dismiss/rebuild it at the new
    // size/font scale instead of leaving it clipped (pass 11).
    private var soundStudioDialog: AlertDialog? = null
    private var queueAdapter: QueueAdapter? = null
    private var queueHeader: TextView? = null
    private var playlistAdapter: PlaylistAdapter? = null
    private var searchField: EditText? = null
    private var lastTapKey: String? = null
    private var lastTapAtMs: Long = 0
    // Scroll position to restore once the (possibly still scanning)
    // list has enough rows: rotation, language toggle, process death.
    private var pendingScrollPos = -1
    private var pendingScrollOffset = 0

    // Precomputed normalized search/sort keys per track URI, rebuilt
    // only when the library changes (see LibraryLogic.TrackKeys).
    private var trackKeys: Map<String, LibraryLogic.TrackKeys> = emptyMap()
    // Playlist-name search keys, keyed by id, invalidated by rename.
    private val playlistNameKeys = HashMap<String, Pair<String, String>>()

    private fun keysFor(track: Track): LibraryLogic.TrackKeys =
        LibraryLogic.keysFor(track, trackKeys)

    private fun buildTrackKeys(tracks: List<Track>): Map<String, LibraryLogic.TrackKeys> =
        LibraryLogic.buildKeys(tracks)

    /**
     * Single place the library is replaced, so indexes stay in sync.
     * The scan path prebuilds [keys] on its background thread
     * (~23 ms at 10k tracks on a desktop JVM; more on a phone), so
     * applying a fresh library never hitches the main thread.
     */
    private fun setLibrary(tracks: List<Track>, keys: Map<String, LibraryLogic.TrackKeys>? = null) {
        library = tracks
        libraryByUri = tracks.associateBy { it.uri }
        trackKeys = keys ?: buildTrackKeys(tracks)
    }

    /**
     * Picked-only library (no media permission), merged exactly
     * like a scan's picked-only fallback so duplicate picks
     * collapse the same way on every path (pass 21: the
     * permission-revoked and pick-result paths set the raw list,
     * so duplicates a scan would collapse reappeared there).
     * Main thread only: reads favorites/playlists.
     */
    private fun pickedOnlyLibrary(picked: List<Track>): List<Track> {
        val referencedUris = HashSet<String>(favorites)
        playlists.forEach { referencedUris.addAll(it.trackUris) }
        store.lastTrack()?.let { referencedUris.add(it.uri) }
        return LibraryLogic.mergeLibrary(emptyList(), picked, referencedUris)
    }

    private val bg = Color.rgb(11, 13, 24)
    private val card = Color.rgb(23, 25, 42)
    // Lightened from (44,47,74) = 1.3:1 on card: card/button
    // boundaries are now 2.4:1 on card, 2.7:1 on bg.
    private val cardStroke = Color.rgb(82, 86, 118)
    private val accent = Color.rgb(167, 139, 250)
    private val accent2 = Color.rgb(96, 165, 250)
    private val textMain = Color.rgb(238, 238, 246)
    private val textDim = Color.rgb(160, 163, 184)
    // Heart tints are immutable and shared by every row; allocating
    // a ColorStateList per row bind was pure scroll churn (pass 15).
    private val heartTintFavorite = ColorStateList.valueOf(accent)
    private val heartTintPlain = ColorStateList.valueOf(textDim)

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            // A connect callback already queued when the activity
            // was destroyed must not resurrect it as listener.
            if (isDestroyed) return
            service = (binder as PlaybackService.LocalBinder).service
            service?.listener = this@MainActivity
            bound = true
            refreshNowPlaying()
            // A tap that arrived before binding finished plays now
            // instead of being silently dropped.
            val (actions, foreground) = pendingServiceActions.drain()
            if (actions.isNotEmpty()) {
                service?.let { svc -> actions.forEach { it(svc) } }
                // The ENSURE intent sent before binding may have
                // torn the empty service down (nothing queued yet);
                // now that the tap has actually started playback,
                // make the service started+foreground for real, or
                // unbinding on activity destroy would kill the music.
                val svc = service
                if (foreground && svc != null && !svc.isStartedForeground) {
                    startForegroundServiceIntent()
                }
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            service = null
            bound = false
        }
    }

    // MediaStore can fire many changes in a burst (downloads, sync);
    // debounce so one burst costs one scan, not dozens. While the
    // activity is not resumed (music playing in the background,
    // downloads landing) changes are only remembered, not scanned:
    // a full library scan for a UI nobody can see is pure battery.
    // One scan on return catches up. The observer stays registered
    // for the activity's life (unregistered in onDestroy) so no
    // change is missed, it just does no work while invisible.
    private var resumed = false
    private var mediaChangedWhilePaused = false
    private var rescanScheduled = false
    private val rescanRunnable = Runnable {
        rescanScheduled = false
        if (hasPermission) scanLibrary()
    }
    private val observer = object : ContentObserver(handler) {
        override fun onChange(selfChange: Boolean, uri: Uri?) {
            // Pass 21: an item change can mean a different file
            // (or different embedded art) under the same URI —
            // MediaStore reuses deleted row ids. Drop that URI's
            // cached cover / "no art" result, or the new song
            // showed the old song's art until process death. A
            // collection URI simply matches no cache key.
            if (uri != null) {
                CoverArt.invalidate(uri.toString())
                if (uri.toString() == coverUri && ::coverView.isInitialized) {
                    coverView.setArt(null)
                    refreshNowPlaying()
                }
            }
            onChange(selfChange)
        }

        override fun onChange(selfChange: Boolean) {
            if (!hasPermission) return
            if (!resumed) {
                mediaChangedWhilePaused = true
                return
            }
            handler.removeCallbacks(rescanRunnable)
            rescanScheduled = true
            handler.postDelayed(rescanRunnable, 1500)
        }
    }

    // Storage mount/unmount (SD card, USB): MediaStore rows appear/
    // vanish without reliably firing the content observer, and
    // SAF-picked files on the volume are not in MediaStore at all.
    // Same visibility rule as the observer (LifecycleLogic):
    // rescan now when visible, one catch-up scan on return when
    // not, never without permission. Remembered "no art" results
    // are forgotten either way, so art re-probes after a remount.
    private val storageReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val action = intent?.action
            if (LifecycleLogic.storageEventClearsNoArt(action)) {
                // Pass 21: bitmaps too, not only "no art" — a
                // swapped card can present different files under
                // the same URIs (see CoverArt.clearAll).
                CoverArt.clearAll()
            }
            when (LifecycleLogic.storageEvent(action, resumed, hasPermission)) {
                LifecycleLogic.StorageEvent.RESCAN_NOW -> {
                    handler.removeCallbacks(rescanRunnable)
                    rescanScheduled = true
                    handler.postDelayed(rescanRunnable, 1500)
                }
                LifecycleLogic.StorageEvent.RESCAN_ON_RESUME ->
                    mediaChangedWhilePaused = true
                LifecycleLogic.StorageEvent.IGNORE -> Unit
            }
        }
    }

    // Slider drags fire dozens of events per second; reconfiguring
    // every hardware effect per event causes jank and audible steps.
    // Store writes stay immediate (the UI reads them back), the
    // hardware apply is coalesced to at most one per 70 ms.
    private val searchRunnable = Runnable { refreshList() }
    private val applyFxRunnable = Runnable { service?.applyFx() }
    private fun scheduleApplyFx() {
        handler.removeCallbacks(applyFxRunnable)
        handler.postDelayed(applyFxRunnable, 70)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = Store(this)
        favorites = store.favorites()
        playlists = store.playlists()
        openPlaylist = playlists.firstOrNull { it.id == store.openPlaylistId }
        if (openPlaylist != null) tab = "playlists"
        // Process-death restore (rotation does not recreate the
        // activity — configChanges handles it — but the system
        // killing the process while backgrounded does): tab, search
        // text, scroll position and a pending M3U export target all
        // come back instead of resetting to All / empty / top, and
        // an export destination the user already picked in the SAF
        // picker is not silently dropped.
        savedInstanceState?.let { state ->
            state.getString("tab")?.takeIf { it in setOf("all", "favorites", "playlists") }
                ?.let { tab = it }
            if (openPlaylist != null) tab = "playlists"
            searchText = LibraryLogic.truncateChars(state.getString("search") ?: "", 1024)
            query = searchText.trim().lowercase(Locale.ROOT)
            pendingScrollPos = state.getInt("scroll_pos", -1)
            pendingScrollOffset = state.getInt("scroll_offset", 0)
            pendingExport = playlists.firstOrNull { it.id == state.getString("pending_export") }
        }
        buildUi()
        bindRequested = bindService(
            Intent(this, PlaybackService::class.java), connection,
            Context.BIND_AUTO_CREATE,
        )
        contentResolver.registerContentObserver(
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, true, observer,
        )
        val storageFilter = IntentFilter().apply {
            addAction(Intent.ACTION_MEDIA_MOUNTED)
            addAction(Intent.ACTION_MEDIA_UNMOUNTED)
            addAction(Intent.ACTION_MEDIA_EJECT)
            addAction(Intent.ACTION_MEDIA_REMOVED)
            addAction(Intent.ACTION_MEDIA_BAD_REMOVAL)
            addDataScheme("file")
        }
        try {
            if (Build.VERSION.SDK_INT >= 33) {
                registerReceiver(storageReceiver, storageFilter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                registerReceiver(storageReceiver, storageFilter)
            }
        } catch (_: Exception) {
        }
        checkPermissionAndScan()
    }

    override fun onPause() {
        super.onPause()
        resumed = false
        // No UI updates while invisible: the seek ticker must not
        // wake the main thread twice a second in the background.
        handler.removeCallbacks(tickerRunnable)
        // A debounced rescan must not fire in the background either;
        // remember it and scan once on return instead.
        if (rescanScheduled) {
            handler.removeCallbacks(rescanRunnable)
            rescanScheduled = false
            mediaChangedWhilePaused = true
        }
        // Music may keep playing in the background and the process
        // may then be killed without a pause/seek ever saving the
        // position: snapshot it on the way out so process-death
        // restore lands here, not at the track start.
        service?.savePositionSnapshot()
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        // Cover cache is discretionary (see CoverArt.trimMemory);
        // the library and its search keys are the UI and stay.
        // Playlist name keys are rebuildable on the next search.
        CoverArt.trimMemory(level)
        if (LifecycleLogic.severeTrim(level)) playlistNameKeys.clear()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("tab", tab)
        outState.putString("search", searchText)
        if (::listView.isInitialized) {
            outState.putInt("scroll_pos", listView.firstVisiblePosition)
            outState.putInt("scroll_offset", listView.getChildAt(0)?.top ?: 0)
        }
        outState.putString("pending_export", pendingExport?.id)
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        // Permission may have been granted/revoked in Settings while we
        // were away; without this the library never rescans on return.
        if (!::store.isInitialized) return
        val granted = checkSelfPermission(audioPermission()) == PackageManager.PERMISSION_GRANTED
        val permissionChanged = granted != hasPermission
        if (permissionChanged) {
            hasPermission = granted
            // Art probes that failed while permission was revoked
            // (or the reverse) must not stick as "no art".
            CoverArt.clearNegativeCache()
            if (granted) scanLibrary() else {
                setLibrary(pickedOnlyLibrary(store.pickedTracks()))
                refreshList()
            }
        }
        // Media changed while invisible: one catch-up scan now that
        // the library is visible again (a permission-grant scan
        // above already covers it, so do not scan twice).
        if (mediaChangedWhilePaused) {
            mediaChangedWhilePaused = false
            if (hasPermission && !permissionChanged) scanLibrary()
        }
        refreshNowPlaying()
        updatePermissionStatus()
        handler.removeCallbacks(tickerRunnable)
        handler.post(tickerRunnable)
    }

    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        // Inside an open playlist, Back returns to the playlist list
        // instead of exiting the app.
        if (openPlaylist != null) {
            openPlaylist = null
            store.openPlaylistId = null
            tab = "playlists"
            pendingScrollPos = -1
            buildUi(); refreshList(); refreshNowPlaying()
        } else {
            super.onBackPressed()
        }
    }

    override fun onDestroy() {
        // Pass 19: guarded like the receiver below — a throw here
        // skipped unbinding, handler cleanup and executor
        // shutdown, leaking the binding/listener and the thread.
        try { contentResolver.unregisterContentObserver(observer) } catch (_: Exception) {}
        try { unregisterReceiver(storageReceiver) } catch (_: Exception) {}
        // Unbind whenever a bind was requested, even if it never
        // connected or has disconnected: otherwise the binding (and
        // this destroyed activity as the service listener) leaks,
        // and a late onServiceConnected refreshes dead views.
        service?.listener = null
        if (bindRequested) {
            bindRequested = false
            try { unbindService(connection) } catch (_: Exception) {}
        }
        bound = false
        service = null
        handler.removeCallbacksAndMessages(null)
        executor.shutdownNow()
        super.onDestroy()
    }

    /**
     * Guarantee the playback service exists and is foreground before
     * playing. Starting it as a plain background service (previous
     * behavior) lets Android 12+ stop it before the first tap, so taps
     * silently did nothing. If binding has not finished yet, the play
     * action is queued and runs in onServiceConnected.
     */
    private fun ensureService(foreground: Boolean = true, action: (PlaybackService) -> Unit) {
        // Already started+foreground: skip the FGS intent, whose
        // onStartCommand rebuilt the notification on every tap and
        // raced prepare/start. A bound-only or stopped service
        // still gets the full startForegroundService path below.
        // Pass 3 ordering: when already bound, run the tap action
        // FIRST so prepareAsync is issued before the
        // startForegroundService binder call; the FGS intent is
        // still sent in the same main-thread turn (contract-safe)
        // and its onStartCommand now dedupes the notification
        // rebuild playAt's notifyState already posted. Unbound:
        // FGS first, as before, to create the service.
        val svc = service
        if (svc != null) {
            action(svc)
            if (foreground && !svc.isStartedForeground) {
                startForegroundServiceIntent()
            }
        } else {
            if (foreground) startForegroundServiceIntent()
            // Queue instead of dropping the tap (also covers a service
            // that disconnected/crashed: bound is false again then).
            pendingServiceActions.enqueue(action, foreground)
            if (foreground) Toast.makeText(this, str.preparing, Toast.LENGTH_SHORT).show()
            if (!bindRequested) {
                bindRequested = bindService(
                    Intent(this, PlaybackService::class.java), connection,
                    Context.BIND_AUTO_CREATE,
                )
            }
        }
    }

    private fun startForegroundServiceIntent() {
        val intent = Intent(this, PlaybackService::class.java)
            .setAction(PlaybackService.ACTION_ENSURE_FOREGROUND)
        try {
            if (Build.VERSION.SDK_INT >= 26) startForegroundService(intent)
            else startService(intent)
        } catch (_: Exception) {
            try { startService(intent) } catch (_: Exception) {}
        }
    }

    private fun playTracks(tracks: List<Track>, pos: Int, shufflePlay: Boolean = false) {
        if (tracks.isEmpty()) return
        val snapshot = tracks.toList()
        if (snapshot.getOrNull(pos) == null) return
        // Debounce: one physical tap must start playback exactly once.
        // A duplicate dispatch for the same track within 600 ms (double
        // tap / repeated click delivery) would tear down the preparing
        // player and could surface a spurious playback error.
        // Key includes the whole queue + position (pass 34,
        // LibraryLogic.tapDebounceKey): tapping the same song in a
        // different list (or its second copy in a playlist) within
        // 600 ms is a real tap, not a duplicate dispatch. Monotonic
        // clock so a wall-clock change cannot extend the window.
        val tapKey = LibraryLogic.tapDebounceKey(snapshot, pos)
        val now = SystemClock.elapsedRealtime()
        if (!shufflePlay && tapKey == lastTapKey && now - lastTapAtMs < 600) return
        lastTapKey = tapKey
        lastTapAtMs = now
        // Notification permission is asked once, contextually at
        // first play — not stacked on the library-permission dialog
        // at launch, and not re-asked on every tap after a denial
        // (the dialog kept opening over the music just started).
        // Pass 3: start playback first, ask after. The permission
        // dialog used to be requested before ensureService, so on
        // the very first tap the system dialog raced (and visually
        // preceded) prepare/start.
        ensureService { it.setQueueAndPlay(snapshot, pos, shufflePlay) }
        if (Build.VERSION.SDK_INT >= 33 && !store.askedNotificationPermission &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            store.askedNotificationPermission = true
            // Pass 6: ask after playback is stable, not in the tap
            // turn — the system dialog IPC/activity launch on the
            // main thread raced prepare/start on the very first
            // tap (onPrepared is delivered on this looper).
            handler.postDelayed({
                if (!isDestroyed &&
                    checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                    PackageManager.PERMISSION_GRANTED
                ) {
                    requestPermissions(
                        arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIF,
                    )
                }
            }, 1_500L)
        }
    }

    // -------------------------------------------------------------- UI
    // Density-independent pixels, correctly rounded at every density
    // (ldpi..xxxhdpi); text sizes use sp via TextView.setTextSize.
    private fun dp(v: Int): Int =
        kotlin.math.max(if (v > 0) 1 else 0, (v * resources.displayMetrics.density + 0.5f).toInt())

    /**
     * TalkBack state text (API 30+; older versions still get
     * [View.isSelected] / the content description). Used for the
     * selected tab/strength choice and slider values, which are
     * otherwise conveyed by fill colour alone.
     */
    private fun View.a11yState(text: String?) {
        if (Build.VERSION.SDK_INT >= 30) stateDescription = text
    }

    /**
     * Show a dialog in the app language direction. A dialog window
     * inherits the *system* locale direction, not the root view's,
     * so in FA on an English-locale phone every plain
     * AlertDialog (permission, track/playlist actions, rename,
     * delete, add/remove) rendered LTR — title, items and buttons
     * mirrored against the RTL app behind it. Queue and Sound
     * Studio already set this in their own OnShowListeners; all
     * other dialogs go through here.
     */
    private fun AlertDialog.Builder.showLocalized(): AlertDialog {
        val dialog = create()
        dialog.setOnShowListener {
            dialog.window?.decorView?.layoutDirection =
                if (str.fa) View.LAYOUT_DIRECTION_RTL else View.LAYOUT_DIRECTION_LTR
        }
        dialog.show()
        return dialog
    }

    /** Remember list scroll + search focus across a UI rebuild. */
    private fun captureUiStateForRebuild(): Boolean {
        if (::listView.isInitialized) {
            pendingScrollPos = listView.firstVisiblePosition
            pendingScrollOffset = listView.getChildAt(0)?.top ?: 0
        }
        return searchField?.hasFocus() == true
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // Rotation, split-screen resize, density/font-scale change:
        // rebuild so layout adapts instead of clipping. Scroll
        // position and search focus survive the rebuild (previously
        // rotation jumped a long library back to the top and dropped
        // the keyboard mid-search).
        val searchHadFocus = captureUiStateForRebuild()
        // Dialogs carry dp/font sizes from the old configuration:
        // buildUi dismisses them, and the one the user had open is
        // rebuilt at the new size instead of vanishing (queue) or
        // staying clipped at the old size/font scale (Sound Studio).
        val restore = LifecycleLogic.dialogRestore(
            queueOpen = queueDialog?.isShowing == true,
            soundStudioOpen = soundStudioDialog?.isShowing == true,
        )
        buildUi()
        refreshList()
        refreshNowPlaying()
        if (searchHadFocus) searchField?.requestFocus()
        when (restore) {
            LifecycleLogic.DialogRestore.QUEUE -> showQueue()
            LifecycleLogic.DialogRestore.SOUND_STUDIO -> showSoundStudio()
            LifecycleLogic.DialogRestore.NONE -> Unit
        }
    }

    private fun rounded(
        color: Int, radius: Int = 16, stroke: Int? = null, strokeWidthDp: Int = 1,
    ): GradientDrawable =
        GradientDrawable().apply {
            setColor(color)
            cornerRadius = dp(radius).toFloat()
            // Hairline stroke lifts cards off the background at every
            // density without heavy shadows.
            setStroke(dp(strokeWidthDp), stroke ?: cardStroke)
        }

    /**
     * Background for interactive views. A plain [rounded] drawable
     * replaces the system background wholesale, which also removes
     * the keyboard/D-pad focus highlight and pressed feedback — focus
     * was invisible on every button. Focused/pressed states get a
     * 2 dp accent ring (accent on card/bg is >6:1).
     */
    private fun focusableRounded(
        color: Int, radius: Int = 16, stroke: Int? = null,
    ): StateListDrawable = StateListDrawable().apply {
        addState(
            intArrayOf(android.R.attr.state_focused),
            rounded(color, radius, accent, strokeWidthDp = 2),
        )
        addState(
            intArrayOf(android.R.attr.state_pressed),
            rounded(color, radius, accent, strokeWidthDp = 2),
        )
        addState(intArrayOf(), rounded(color, radius, stroke))
    }

    /** Focus/pressed selector ring for list rows. */
    private fun listSelector(): StateListDrawable = StateListDrawable().apply {
        addState(
            intArrayOf(android.R.attr.state_focused),
            rounded(Color.TRANSPARENT, 14, accent, strokeWidthDp = 2),
        )
        addState(
            intArrayOf(android.R.attr.state_pressed),
            rounded(Color.TRANSPARENT, 14, accent, strokeWidthDp = 2),
        )
        addState(intArrayOf(), rounded(Color.TRANSPARENT, 14, Color.TRANSPARENT))
    }

    /** Accent gradient for the one primary action (Sound Studio). */
    private fun accentGradient(radius: Int = 20, stroke: Int? = null): GradientDrawable =
        GradientDrawable(
            GradientDrawable.Orientation.LEFT_RIGHT,
            intArrayOf(accent, accent2),
        ).apply {
            cornerRadius = dp(radius).toFloat()
            if (stroke != null) setStroke(dp(2), stroke)
        }

    private fun focusableGradient(radius: Int = 20): StateListDrawable =
        StateListDrawable().apply {
            // Dark ring on the light gradient (accent-on-accent2
            // would vanish); black is >7:1 on both gradient ends.
            addState(
                intArrayOf(android.R.attr.state_focused),
                accentGradient(radius, Color.BLACK),
            )
            addState(
                intArrayOf(android.R.attr.state_pressed),
                accentGradient(radius, Color.BLACK),
            )
            addState(intArrayOf(), accentGradient(radius))
        }

    private fun label(text: String, size: Float = 15f, color: Int = textMain, bold: Boolean = false): TextView =
        TextView(this).apply {
            this.text = text
            textSize = size
            setTextColor(color)
            if (bold) setTypeface(typeface, Typeface.BOLD)
        }

    private fun pillButton(text: String, filled: Boolean = false): Button =
        Button(this).apply {
            this.text = text
            textSize = 14f
            isAllCaps = false
            setTextColor(if (filled) Color.BLACK else textMain)
            background = focusableRounded(if (filled) accent else card, 20)
            setPadding(dp(14), dp(6), dp(14), dp(6))
            minHeight = dp(48)
            minWidth = dp(48)
            // Two lines at large font scales / long FA labels rather
            // than clipped single-line text.
            maxLines = 2
            ellipsize = android.text.TextUtils.TruncateAt.END
            gravity = Gravity.CENTER
        }

    /**
     * Icon-only control using a bundled vector drawable — identical on
     * every device/DPI, never rendered as a color emoji (unlike
     * unicode play/pause/prev/next glyphs in text).
     */
    private fun iconButton(iconRes: Int, description: String, filled: Boolean = false): ImageButton =
        ImageButton(this).apply {
            setImageResource(iconRes)
            contentDescription = description
            background = focusableRounded(if (filled) accent else card, 20)
            imageTintList = ColorStateList.valueOf(if (filled) Color.BLACK else textMain)
            scaleType = ImageView.ScaleType.CENTER_INSIDE
            minimumWidth = dp(52)
            minimumHeight = dp(52)
            setPadding(dp(13), dp(13), dp(13), dp(13))
        }

    private fun buildUi() {
        str = Strings(store.language == "fa")
        // Fresh views: a seek drag interrupted by rotation never
        // fires onStopTrackingTouch on the old SeekBar, so `seeking`
        // would stay true and freeze the new seek bar; likewise the
        // ticker's change-cache would leave the new time/duration
        // labels at 0:00 (forever, while paused).
        queueDialog?.dismiss()
        soundStudioDialog?.dismiss()
        seeking = false
        lastTickerPosSec = -1L
        lastTickerDurSec = -1L
        trackAdapter = null
        playlistAdapter = null
        // Width counts too, not just height/font: a narrow tall
        // phone (or split-screen pane) must compact and, past the
        // effective-width floor, stack the header pills instead of
        // clipping the title / pushing GitHub off-screen. Pure
        // decision in LibraryLogic.mainLayout (unit-tested); the
        // side pad also caps the content column on tablets.
        val layout = LibraryLogic.mainLayout(
            resources.configuration.screenWidthDp,
            resources.configuration.screenHeightDp,
            resources.configuration.fontScale,
        )
        val compact = layout.compact
        val sidePadDp = layout.sidePadDp
        root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(bg)
            setPadding(dp(sidePadDp), dp(if (compact) 6 else 14), dp(sidePadDp), dp(10))
            layoutDirection = if (str.fa) View.LAYOUT_DIRECTION_RTL else View.LAYOUT_DIRECTION_LTR
            // Edge-to-edge (enforced on Android 15 / targetSdk 35): pad
            // the root by the status/navigation bar insets so the
            // header (title, FA, GitHub) never sits under the clock /
            // status icons and the footer attribution stays above the
            // navigation bar. Base padding is added on top of insets.
            setOnApplyWindowInsetsListener { v, insets ->
                val left: Int
                val top: Int
                val right: Int
                val bottom: Int
                if (Build.VERSION.SDK_INT >= 30) {
                    val bars = insets.getInsets(
                        WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
                    )
                    left = bars.left; top = bars.top; right = bars.right; bottom = bars.bottom
                } else {
                    @Suppress("DEPRECATION")
                    left = insets.systemWindowInsetLeft
                    @Suppress("DEPRECATION")
                    top = insets.systemWindowInsetTop
                    @Suppress("DEPRECATION")
                    right = insets.systemWindowInsetRight
                    @Suppress("DEPRECATION")
                    bottom = insets.systemWindowInsetBottom
                }
                v.setPadding(dp(sidePadDp) + left, dp(if (compact) 6 else 14) + top, dp(sidePadDp) + right, dp(10) + bottom)
                insets
            }
        }

        // Header: Samava + language toggle + Donate pill + GitHub.
        // Start/end margins + root layoutDirection mirror the whole
        // header in FA/RTL. When the effective width is too small
        // for all four on one row (narrow / large font), the pills
        // move to a second row instead of squeezing the title or
        // pushing GitHub off the edge; in one row they are
        // width-capped and wrap. Title/subtitle ellipsize rather
        // than hard-clip as the last resort.
        val header = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val headerRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val titleBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            minimumWidth = 0
        }
        titleBox.addView(label("Samava", layout.titleSp, textMain, bold = true).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        })
        titleBox.addView(label(str.offlinePlayer, 11f, textDim).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        })
        headerRow.addView(titleBox, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        val langButton = pillButton(if (str.fa) "EN" else "FA").apply {
            contentDescription = if (str.fa) "English" else "فارسی"
            setPadding(dp(layout.headerPillPadDp), dp(6), dp(layout.headerPillPadDp), dp(6))
            if (!layout.headerTwoRows) maxWidth = dp(layout.headerLangMaxDp)
        }
        langButton.setOnClickListener {
            store.language = if (str.fa) "en" else "fa"
            captureUiStateForRebuild()
            buildUi()
            refreshList()
            refreshNowPlaying()
            // Notification/session action labels follow the language
            // at once, not at the next track change; the widget too,
            // even when the service is not bound yet.
            service?.refreshNotification()
            SamavaWidget.updateAll(this)
        }
        val github = ImageButton(this).apply {
            setImageResource(R.drawable.ic_github)
            background = focusableRounded(Color.TRANSPARENT, 20, Color.TRANSPARENT)
            contentDescription = str.githubTip
            setPadding(dp(8), dp(8), dp(8), dp(8))
            layoutParams = LinearLayout.LayoutParams(dp(48), dp(48))
            setOnClickListener { openGithub() }
        }
        val donateButton = pillButton(str.donate).apply {
            contentDescription = str.donateTip
            setPadding(dp(layout.headerPillPadDp), dp(6), dp(layout.headerPillPadDp), dp(6))
            if (!layout.headerTwoRows) maxWidth = dp(layout.headerDonateMaxDp)
        }
        donateButton.setOnClickListener { openDonate() }
        if (layout.headerTwoRows) {
            headerRow.addView(github)
            header.addView(headerRow)
            val pillRow = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, dp(4), 0, 0)
            }
            pillRow.addView(langButton, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(4) })
            pillRow.addView(donateButton, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ))
            header.addView(pillRow)
        } else {
            headerRow.addView(langButton, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(4) })
            headerRow.addView(donateButton, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(4) })
            headerRow.addView(github)
            header.addView(headerRow)
        }
        root.addView(header)
        if (!compact) root.addView(label(str.musicStays, 12f, textDim).apply { setPadding(0, dp(4), 0, dp(8)); maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })

        // Search + add music.
        val searchRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val search = EditText(this).apply {
            // Restore the query across UI rebuilds (tab/language/rotation):
            // previously the list stayed filtered by invisible text.
            // Set before the watcher is attached so it does not refire.
            setText(searchText)
            setSelection(searchText.length)
            minHeight = dp(48)
            minimumWidth = 0
            hint = str.searchHint
            setHintTextColor(textDim)
            setTextColor(textMain)
            background = focusableRounded(card, 14)
            setPadding(dp(14), dp(10), dp(14), dp(10))
            textSize = 15f
            setSingleLine()
            addTextChangedListener(object : TextWatcher {
                override fun afterTextChanged(s: Editable?) {
                    // Surrogate-safe cap (pass 20): take() could
                    // split an emoji at the boundary and restore a
                    // replacement box into the field on rebuild.
                    searchText = LibraryLogic.truncateChars(s?.toString() ?: "", 1024)
                    query = searchText.trim().lowercase(Locale.ROOT)
                    // Coalesce fast typing into one filter/sort pass.
                    handler.removeCallbacks(searchRunnable)
                    handler.postDelayed(searchRunnable, 150)
                }
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            })
        }
        searchField = search
        searchRow.addView(search, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        // Capped + tighter padding when narrow/large-font: the FA
        // label wraps to two lines instead of squeezing the search
        // field to nothing or overflowing the row.
        val addButton = pillButton(str.addMusic, filled = true).apply {
            setPadding(dp(layout.headerPillPadDp), dp(6), dp(layout.headerPillPadDp), dp(6))
            maxWidth = dp(if (layout.narrow) 112 else 144)
        }
        addButton.setOnClickListener { pickFiles() }
        // Margin via explicit LayoutParams: the button has no
        // layoutParams until it is added, so setting marginStart on
        // the (null) params silently did nothing and the button
        // touched the search field.
        searchRow.addView(
            addButton,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginStart = dp(8) },
        )
        root.addView(searchRow)

        // Tabs: All / Favorites / Playlists (always visible).
        val tabs = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(10), 0, dp(6))
        }
        listOf("all" to str.all, "favorites" to str.favorites, "playlists" to str.playlists)
            .forEachIndexed { index, (key, text) ->
                // Tighter padding/text when narrow or large-font so
                // Favorites/Playlists (long in FA) stay readable in
                // their third of the row instead of ellipsizing.
                val b = pillButton(text, filled = tab == key).apply {
                    textSize = layout.tabTextSp
                    setPadding(dp(layout.tabPadDp), dp(6), dp(layout.tabPadDp), dp(6))
                    minWidth = 0
                }
                b.isSelected = tab == key
                b.a11yState(if (tab == key) str.selectedState else null)
                b.setOnClickListener {
                    // Re-tapping Playlists while a playlist is open goes
                    // back to the playlist list (there was no way back
                    // except via another tab).
                    if (key == "playlists" && tab == "playlists" && openPlaylist != null) {
                        openPlaylist = null
                        store.openPlaylistId = null
                    }
                    tab = key
                    if (key != "playlists") {
                        openPlaylist = null
                        store.openPlaylistId = null
                    }
                    // Navigation starts at the top; a scroll restore
                    // captured for the previous list must not leak in.
                    pendingScrollPos = -1
                    buildUi()
                    refreshList()
                    refreshNowPlaying()
                }
                tabs.addView(b, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                    // No trailing margin after the last tab (it
                    // wasted width and uncentred the row in RTL).
                    if (index < 2) marginEnd = dp(6)
                })
            }
        root.addView(tabs)

        // Sort + count.
        val sortRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        countLabel = label("", 12f, textDim).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            // It doubles as the playlist-actions button inside an open
            // playlist, so it needs a real touch target, not text height.
            minHeight = dp(48)
            gravity = Gravity.CENTER_VERTICAL
            background = focusableRounded(Color.TRANSPARENT, 10, Color.TRANSPARENT)
        }
        sortRow.addView(countLabel, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        val sortLabel = label(str.sort, 12f, textDim).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        }
        sortRow.addView(sortLabel)
        val spinner = Spinner(this)
        sortSpinner = spinner
        spinner.id = View.generateViewId()
        sortLabel.labelFor = spinner.id
        val sortOptions = listOf(str.sortTitle, str.sortArtist, str.sortSize, str.sortRecent)
        val sortKeys = listOf("title", "artist", "size", "recent")
        spinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_item, sortOptions).apply {
            setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item)
        }
        spinner.setPopupBackgroundDrawable(rounded(card, 12))
        spinner.minimumHeight = dp(48)
        // No contentDescription: it would replace the selected
        // sort value in TalkBack's utterance; the visible "Sort"
        // label is associated via labelFor above instead.
        spinner.setSelection(sortKeys.indexOf(store.sortMode).coerceAtLeast(0))
        spinner.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
            override fun onItemSelected(parent: AdapterView<*>?, view: View?, pos: Int, id: Long) {
                if (store.sortMode != sortKeys[pos]) {
                    store.sortMode = sortKeys[pos]
                    refreshList()
                }
            }
            override fun onNothingSelected(parent: AdapterView<*>?) {}
        }
        updateSortSpinnerEnabled()
        // Fixed cap on narrow screens so a large-font spinner can
        // never push the count label off the row; its own text
        // ellipsizes inside the cap.
        sortRow.addView(
            spinner,
            LinearLayout.LayoutParams(
                if (layout.narrow) dp(128) else ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ),
        )
        root.addView(sortRow)

        statusLabel = label("", 13f, accent).apply {
            visibility = View.GONE
            setPadding(dp(12), dp(8), dp(12), dp(8))
            minHeight = dp(48)
            gravity = Gravity.CENTER_VERTICAL
            background = focusableRounded(card, 14)
            // Scanning / permission status is announced to TalkBack
            // instead of appearing silently.
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        // Pass 32: a rebuild (rotation, language, tab) during a
        // scan recreated this label hidden, and
        // updatePermissionStatus deliberately does nothing while
        // scanning — so "Scanning…" vanished for the rest of the
        // scan and the library looked idle/stale. Restore it;
        // the scan completion hides it as before.
        if (scanning) {
            statusLabel.text = str.scanning
            statusLabel.visibility = View.VISIBLE
        }
        root.addView(statusLabel)

        listView = ListView(this).apply {
            divider = null
            setBackgroundColor(Color.TRANSPARENT)
            selector = listSelector()
        }
        root.addView(listView, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))

        // Now playing card.
        val nowCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = rounded(card, 18)
            setPadding(
                dp(layout.nowCardPadDp), dp(12),
                dp(layout.nowCardPadDp), dp(12),
            )
        }
        val nowHeader = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        nowHeader.addView(
            label(str.nowPlaying.uppercase(Locale.ROOT), 11f, textDim).apply {
                maxLines = 1
                ellipsize = android.text.TextUtils.TruncateAt.END
            },
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        val queueButton = pillButton(str.queue).apply {
            textSize = 13f
            minHeight = dp(48)
            setPadding(dp(layout.headerPillPadDp), dp(6), dp(layout.headerPillPadDp), dp(6))
            maxWidth = dp(112)
            contentDescription = str.upNext
            setOnClickListener { showQueue() }
        }
        nowHeader.addView(queueButton)
        nowCard.addView(nowHeader)
        // Artwork + title/artist row. The cover is sized in dp (all
        // densities), smaller on short/compact screens so transport
        // and Sound Studio stay visible without scrolling. In RTL
        // the row mirrors automatically (art at the reading start).
        val nowRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(8), 0, dp(4))
        }
        coverView = CoverView(this).apply {
            contentDescription = str.albumArtMissing
            layoutParams = LinearLayout.LayoutParams(dp(layout.artDp), dp(layout.artDp)).apply {
                marginEnd = dp(if (layout.narrow) 10 else 14)
            }
        }
        nowRow.addView(coverView)
        val nowText = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            minimumWidth = 0
        }
        nowTitle = label(str.pickSong, 17f, textMain, bold = true).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            // Track changes are announced (polite: never interrupts).
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        nowArtist = label(str.musicStays, 13f, textDim).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        }
        nowText.addView(nowTitle)
        nowText.addView(nowArtist)
        nowRow.addView(
            nowText,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        nowCard.addView(nowRow)
        // A rebuilt UI (rotation/language) gets a fresh CoverView;
        // forget the shown URI so refreshNowPlaying rebinds the art.
        coverUri = null
        // Fresh transport buttons: forget shown shuffle/repeat so
        // refreshNowPlaying re-applies their background/tint.
        lastShuffleShown = null
        lastRepeatShown = null
        seekBar = SeekBar(this).apply {
            max = 1000
            // D-pad/keyboard steps of 1/1000 of the song were
            // unusable; 1% per press is a real seek.
            keyProgressIncrement = 10
            contentDescription = str.seek
            minimumHeight = dp(48)
            progressTintList = ColorStateList.valueOf(accent)
            thumbTintList = ColorStateList.valueOf(accent)
            // Track lightened from (86,90,120)=2.6:1 on card to 3.4:1.
            progressBackgroundTintList = ColorStateList.valueOf(Color.rgb(104, 108, 140))
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(sb: SeekBar?, progress: Int, fromUser: Boolean) {
                    // Keyboard / D-pad / TalkBack adjustment never
                    // fires the tracking callbacks, so it moved the
                    // thumb and the ticker then snapped it back —
                    // seeking was touch-only. Touch drags are
                    // excluded via `seeking` (set before progress
                    // changes) and still seek once, on release.
                    if (fromUser && !seeking) seekToProgress(progress)
                }
                override fun onStartTrackingTouch(sb: SeekBar?) { seeking = true }
                override fun onStopTrackingTouch(sb: SeekBar?) {
                    seeking = false
                    seekToProgress(sb?.progress ?: 0)
                }
            })
        }
        nowCard.addView(seekBar)
        val timeRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        timeLabel = label("0:00", 12f, textDim)
        durationLabel = label("0:00", 12f, textDim).apply { gravity = Gravity.END }
        timeRow.addView(timeLabel, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        timeRow.addView(durationLabel, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        nowCard.addView(timeRow)
        val controls = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
        }
        shuffleButton = iconButton(R.drawable.ic_shuffle, str.shufflePlay)
        // Transport goes through ensureService so taps before binding
        // (or after a service disconnect) are queued, not dropped.
        // Shuffle/repeat do not start the foreground service by themselves.
        shuffleButton.setOnClickListener { ensureService(foreground = false) { it.setShuffle(!it.shuffle) } }
        val prevButton = iconButton(R.drawable.ic_prev, str.previous)
        prevButton.setOnClickListener { if (service == null || service!!.queue.isNotEmpty()) ensureService { it.previous() } }
        playButton = iconButton(R.drawable.ic_play, str.play, filled = true)
        playButton.setOnClickListener {
            // Nothing queued and service known: do not start an empty
            // foreground service just to show a "Samava" notification.
            if (service == null || service!!.queue.isNotEmpty()) {
                ensureService { it.togglePlayPause() }
            }
        }
        val nextButton = iconButton(R.drawable.ic_next, str.next)
        nextButton.setOnClickListener { if (service == null || service!!.queue.isNotEmpty()) ensureService { it.next(auto = false) } }
        repeatButton = iconButton(R.drawable.ic_repeat, str.repeat)
        repeatButton.setOnClickListener { ensureService(foreground = false) { it.setRepeat(!it.repeat) } }
        listOf(shuffleButton, prevButton, playButton, nextButton, repeatButton)
            .forEachIndexed { i, b ->
                // Weighted widths shrink below 52 dp on narrow
                // screens; the default 13 dp icon padding would
                // leave a sliver of glyph. Tighter padding keeps
                // the vector icon legible at every width.
                if (layout.narrow) b.setPadding(dp(8), dp(8), dp(8), dp(8))
                controls.addView(
                    b,
                    LinearLayout.LayoutParams(
                        0, dp(if (compact) 48 else 56),
                        if (b === playButton) layout.transportPlayWeight else 1f,
                    ).apply { if (i > 0) marginStart = dp(layout.transportGapDp) },
                )
            }
        nowCard.addView(controls)
        // Sound Studio: large, high-contrast, always visible in the
        // Now Playing card — no scrolling or hunting required.
        val fxButton = pillButton(str.soundStudio, filled = true).apply {
            background = focusableGradient(20)
            // A step smaller when narrow/large-font so the full
            // label + icon fit on one line; still wraps to two
            // lines (pillButton) rather than clipping, and the
            // weighted list above absorbs any extra height.
            textSize = layout.soundStudioTextSp
            setTypeface(typeface, Typeface.BOLD)
            minimumHeight = dp(if (compact) 48 else 56)
            setPadding(dp(12), dp(6), dp(12), dp(6))
            val icon = getDrawable(R.drawable.ic_equalizer)?.mutate()
            icon?.setTint(Color.BLACK)
            icon?.setBounds(0, 0, dp(layout.soundStudioIconDp), dp(layout.soundStudioIconDp))
            setCompoundDrawablesRelative(icon, null, null, null)
            compoundDrawablePadding = dp(10)
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(if (compact) 8 else 12) }
        }
        fxButton.setOnClickListener { showSoundStudio() }
        nowCard.addView(fxButton)
        root.addView(nowCard)
        if (!compact) root.addView(label("${str.privateNote} · ${str.ownerCredit}", 11f, textDim).apply {
            gravity = Gravity.CENTER
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(0, dp(8), 0, dp(2))
        })

        setContentView(root)
        // Root is rebuilt on tab/language change; re-apply insets so
        // the new root gets status/navigation padding immediately.
        root.requestApplyInsets()
    }

    /** Seek to a 0..1000 seek-bar progress (touch, keys, TalkBack). */
    private fun seekToProgress(progress: Int) {
        // Restored track has no player yet: fall back to the
        // library duration so scrubbing still works.
        val dur = service?.let {
            if (it.durationMs > 0) it.durationMs
            else (it.currentTrack?.durationMs ?: 0L)
                .coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
        } ?: 0
        if (dur > 0) {
            // Long math (LibraryLogic.seekMsForProgress, pass 22):
            // Float landed seconds off on multi-hour files.
            service?.seekTo(LibraryLogic.seekMsForProgress(progress, dur.toLong()))
        }
    }

    private fun openGithub() {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://github.com/SAMYARBAHRAMI")))
        } catch (_: Exception) {
            Toast.makeText(this, "https://github.com/SAMYARBAHRAMI", Toast.LENGTH_LONG).show()
        }
    }

    /** Owner's donate page (Daramet); opened only on explicit tap. */
    private fun openDonate() {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://daramet.com/SAMYARBAHRAMI")))
        } catch (_: Exception) {
            Toast.makeText(this, "https://daramet.com/SAMYARBAHRAMI", Toast.LENGTH_LONG).show()
        }
    }

    // ---------------------------------------------------------- library
    private fun audioPermission(): String =
        if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO
        else Manifest.permission.READ_EXTERNAL_STORAGE

    private fun checkPermissionAndScan() {
        hasPermission = checkSelfPermission(audioPermission()) == PackageManager.PERMISSION_GRANTED
        if (hasPermission) {
            scanLibrary()
        } else {
            // Pass 21: SAF-picked tracks need no media permission,
            // but a cold start without it never loaded them — the
            // library showed empty on every launch until the user
            // picked files again (or toggled the permission, whose
            // onResume path did load them). Load them in the
            // background like a scan; a permission grant meanwhile
            // supersedes this with the full scan.
            val referencedUris = HashSet<String>(favorites)
            playlists.forEach { referencedUris.addAll(it.trackUris) }
            store.lastTrack()?.let { referencedUris.add(it.uri) }
            submitBackground {
                // Same picked-only merge as a scan without
                // permission, so duplicate picks collapse alike.
                val picked = LibraryLogic.mergeLibrary(
                    emptyList(), store.pickedTracks(), referencedUris,
                )
                val keys = LibraryLogic.buildKeys(picked)
                handler.post {
                    if (!isDestroyed && !hasPermission) {
                        setLibrary(picked, keys)
                        refreshList()
                    }
                }
            }
            refreshList()
            if (!store.askedPermission) showPermissionDialog()
        }
        updatePermissionStatus()
    }

    /** Denied library permission gets a visible path to Settings. */
    private fun updatePermissionStatus() {
        if (!::statusLabel.isInitialized || scanning) return
        if (!hasPermission && store.askedPermission) {
            statusLabel.text = "${str.permissionTitle}  ${str.openSettings}"
            statusLabel.contentDescription = statusLabel.text
            statusLabel.isFocusable = true
            statusLabel.visibility = View.VISIBLE
            statusLabel.setOnClickListener {
                try {
                    startActivity(
                        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
                            .setData(Uri.parse("package:$packageName")),
                    )
                } catch (_: Exception) {}
            }
        } else {
            statusLabel.text = ""
            statusLabel.contentDescription = null
            statusLabel.isFocusable = false
            statusLabel.visibility = View.GONE
            statusLabel.setOnClickListener(null)
        }
    }

    private fun showPermissionDialog() {
        AlertDialog.Builder(this)
            .setTitle(str.permissionTitle)
            .setMessage(str.permissionBody)
            .setPositiveButton(str.allow) { _, _ ->
                store.askedPermission = true
                requestPermissions(arrayOf(audioPermission()), REQ_AUDIO)
            }
            .setNeutralButton(str.browseFiles) { _, _ ->
                store.askedPermission = true
                pickFiles()
            }
            .setNegativeButton(str.cancel) { _, _ -> store.askedPermission = true }
            .showLocalized()
            .apply {
                // Pass 20: dismissing by Back / tapping outside is
                // also an answer. Without this askedPermission
                // stayed false, the dialog reappeared on every cold
                // start, and the Settings status line (gated on it)
                // never showed.
                setOnCancelListener {
                    store.askedPermission = true
                    updatePermissionStatus()
                }
            }
    }

    override fun onRequestPermissionsResult(code: Int, perms: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, perms, results)
        if (code == REQ_AUDIO) {
            // Pass 20: an empty result array means the request was
            // interrupted (process/config churn), not denied — the
            // old code read it as a denial and toasted over a
            // permission that may in fact have been granted. Trust
            // the live permission state, toast only on a real denial.
            hasPermission = if (results.isEmpty()) {
                checkSelfPermission(audioPermission()) ==
                    PackageManager.PERMISSION_GRANTED
            } else {
                results.firstOrNull() == PackageManager.PERMISSION_GRANTED
            }
            if (hasPermission) {
                CoverArt.clearNegativeCache()
                scanLibrary()
            } else {
                refreshList()
                updatePermissionStatus()
                if (results.isNotEmpty()) {
                    Toast.makeText(this, str.permissionBody, Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun scanLibrary() {
        if (scanning) {
            // A change during a scan must not be lost.
            rescanPending = true
            return
        }
        scanning = true
        statusLabel.text = str.scanning
        statusLabel.contentDescription = null
        statusLabel.isFocusable = false
        statusLabel.visibility = View.VISIBLE
        statusLabel.setOnClickListener(null)
        // URIs something references (playlists, favorites, last
        // track), snapshotted here on the main thread: the scan's
        // duplicate merge must never drop a picked track a playlist
        // points at (LibraryLogic.mergeLibrary).
        val referencedUris = HashSet<String>(favorites)
        playlists.forEach { referencedUris.addAll(it.trackUris) }
        store.lastTrack()?.let { referencedUris.add(it.uri) }
        // Previous library + search keys (immutable snapshots, only
        // ever replaced wholesale by setLibrary): a rescan reuses
        // keys for unchanged tracks instead of re-normalizing the
        // whole library for a one-file change (pass 15).
        val previousByUri = libraryByUri
        val previousKeys = trackKeys
        val submitted = submitBackground {
          try {
            val tracks = mutableListOf<Track>()
            var queryFailed = false
            try {
                val projection = mutableListOf(
                    MediaStore.Audio.Media._ID,
                    MediaStore.Audio.Media.TITLE,
                    MediaStore.Audio.Media.ARTIST,
                    MediaStore.Audio.Media.ALBUM,
                    MediaStore.Audio.Media.DURATION,
                    MediaStore.Audio.Media.SIZE,
                    MediaStore.Audio.Media.DATE_ADDED,
                    MediaStore.Audio.Media.DISPLAY_NAME,
                )
                // album_artist / genre columns exist only from
                // API 30; projecting them on Android 7-10 throws
                // and would fail the whole scan. Search-only
                // metadata, so older phones simply lack it.
                if (Build.VERSION.SDK_INT >= 30) {
                    projection.add(MediaStore.Audio.Media.ALBUM_ARTIST)
                    projection.add(MediaStore.Audio.Media.GENRE)
                }
                val cursor = contentResolver.query(
                    MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    projection.toTypedArray(),
                    "${MediaStore.Audio.Media.IS_MUSIC} != 0",
                    null,
                    "${MediaStore.Audio.Media.TITLE} COLLATE NOCASE ASC",
                )
                // A null cursor is a provider failure, not an empty
                // library: treating it as empty wiped the visible
                // library down to picked tracks only.
                if (cursor == null) queryFailed = true
                cursor?.use { cursor ->
                    val idI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
                    val titleI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.TITLE)
                    val artistI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ARTIST)
                    val albumI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM)
                    val durI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DURATION)
                    val sizeI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.SIZE)
                    val addedI = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DATE_ADDED)
                    val nameI = cursor.getColumnIndex(MediaStore.Audio.Media.DISPLAY_NAME)
                    // Optional columns: -1 when absent, never throw
                    // the whole scan away for search-only metadata.
                    val albumArtistI =
                        cursor.getColumnIndex(MediaStore.Audio.Media.ALBUM_ARTIST)
                    val genreI = cursor.getColumnIndex(MediaStore.Audio.Media.GENRE)
                    val nowSec = System.currentTimeMillis() / 1000
                    // Pre-size for a large library instead of
                    // repeatedly growing (and copying) the list.
                    if (cursor.count > 0) {
                        (tracks as? ArrayList<Track>)
                            ?.ensureCapacity(minOf(cursor.count, 200_000))
                    }
                    // Pass 22: bounded like every persisted
                    // collection (200k). A corrupt/hostile provider
                    // returning unbounded rows OOM'd the scan (and
                    // the keys/merge built on it) instead of
                    // showing the first 200k songs.
                    while (tracks.size < 200_000 && cursor.moveToNext()) {
                        val id = cursor.getLong(idI)
                        // A non-positive id builds an unplayable
                        // .../0 URI; such a corrupt row is not a song.
                        if (id <= 0) continue
                        val uri = ContentUris.withAppendedId(
                            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, id,
                        )
                        // Labels are cleaned at the boundary (blank /
                        // control-char / over-long tags must not break
                        // rows or search), same rules as persistence.
                        tracks.add(
                            Track(
                                uri = uri.toString(),
                                // Blank/"<unknown>" titles fall back
                                // to the file-name stem the user
                                // knows (LibraryLogic.mediaTitle).
                                title = LibraryLogic.mediaTitle(
                                    cursor.getString(titleI),
                                    if (nameI >= 0) cursor.getString(nameI) else null,
                                ),
                                artist = LibraryLogic.mediaLabel(cursor.getString(artistI)),
                                album = LibraryLogic.mediaLabel(cursor.getString(albumI)),
                                // Clamped like persisted durations: a
                                // corrupt huge value must not break
                                // seek/time math downstream.
                                durationMs = cursor.getLong(durI)
                                    .coerceIn(0, 30L * 24 * 3600 * 1000),
                                sizeBytes = cursor.getLong(sizeI).coerceAtLeast(0),
                                // Future DATE_ADDED (added while the
                                // clock was set ahead) must not pin
                                // the track atop "Recently added".
                                dateAdded = LifecycleLogic.clampDateAddedSec(
                                    cursor.getLong(addedI), nowSec,
                                ),
                                albumArtist = if (albumArtistI >= 0) {
                                    LibraryLogic.mediaLabel(cursor.getString(albumArtistI))
                                } else "",
                                genre = if (genreI >= 0) {
                                    LibraryLogic.mediaLabel(cursor.getString(genreI))
                                } else "",
                            ),
                        )
                    }
                }
            } catch (_: Exception) {
                queryFailed = true
            }
            var picked = store.pickedTracks()
            if (!store.pickedAlbumBackfilled) {
                // Older builds saved SAF picks without the album tag,
                // so album search could never match them. Re-probe
                // once on this background thread, then never again.
                var changed = false
                picked = picked.map { t ->
                    if (t.album.isNotBlank()) t else {
                        val probed = trackFromUri(Uri.parse(t.uri))
                        // Pass 23: fill only what is missing. The
                        // old copy overwrote a stored genre /
                        // albumArtist with the probe's blank when
                        // the file had a genre but no album tag,
                        // permanently losing that search metadata.
                        val merged = t.copy(
                            album = probed.album,
                            artist = t.artist.ifBlank { probed.artist },
                            albumArtist = t.albumArtist.ifBlank { probed.albumArtist },
                            genre = t.genre.ifBlank { probed.genre },
                            durationMs = if (t.durationMs > 0) t.durationMs else probed.durationMs,
                        )
                        if (merged != t) changed = true
                        merged
                    }
                }.toMutableList()
                if (changed) store.savePickedTracks(picked)
                store.pickedAlbumBackfilled = true
            }
            // De-duplicated merge: a song picked via "Add music"
            // that MediaStore already scanned must not appear
            // twice under its two different URIs.
            val merged = LibraryLogic.mergeLibrary(tracks, picked, referencedUris)
            val keys = LibraryLogic.buildKeys(merged, previousByUri, previousKeys)
            val pickedOnly = LibraryLogic.mergeLibrary(emptyList(), picked, referencedUris)
            // Subset of the just-keyed merge (plus any picked track
            // the merge dropped as a duplicate): reuse, don't
            // re-normalize every picked track on every scan.
            val pickedKeys = LibraryLogic.keysSubset(pickedOnly, keys)
            handler.post {
                scanning = false
                if (isDestroyed) return@post
                // Permission may have been revoked in Settings while
                // this scan ran (the query may already have read
                // every row): applying the full result after
                // onResume fell back to picked tracks would
                // resurrect the revoked library. A transient
                // MediaStore failure (provider restarting, storage
                // unmounting mid-scan) keeps the existing library.
                val grantedNow = checkSelfPermission(audioPermission()) ==
                    PackageManager.PERMISSION_GRANTED
                hasPermission = grantedNow
                when (LifecycleLogic.scanApply(queryFailed, library.isEmpty(), grantedNow)) {
                    LifecycleLogic.ScanApply.FULL -> setLibrary(merged, keys)
                    LifecycleLogic.ScanApply.PICKED_ONLY -> setLibrary(pickedOnly, pickedKeys)
                    LifecycleLogic.ScanApply.KEEP_EXISTING -> Unit
                }
                statusLabel.text = ""
                statusLabel.visibility = View.GONE
                refreshList()
                updatePermissionStatus()
                if (rescanPending) {
                    rescanPending = false
                    if (grantedNow) scanLibrary()
                }
            }
          } catch (_: Throwable) {
            // Pass 19: anything escaping the scan body (the query
            // itself was already guarded; picked-track loading,
            // metadata probing, merge/key building were not) used
            // to kill the task with `scanning` stuck true — the
            // "Scanning…" label stayed forever and every later
            // scan only set rescanPending, so the library never
            // refreshed again. Keep the existing library, reset
            // the flag, and honor a queued rescan.
            handler.post {
                scanning = false
                if (isDestroyed) return@post
                statusLabel.text = ""
                statusLabel.visibility = View.GONE
                refreshList()
                updatePermissionStatus()
                if (rescanPending) {
                    rescanPending = false
                    if (hasPermission) scanLibrary()
                }
            }
          }
        }
        if (!submitted) {
            scanning = false
            statusLabel.text = ""
            statusLabel.visibility = View.GONE
        }
    }

    private fun pickFiles() {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            type = "audio/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            addCategory(Intent.CATEGORY_OPENABLE)
        }
        try {
            startActivityForResult(intent, REQ_PICK)
        } catch (_: Exception) {
            Toast.makeText(this, str.unplayable, Toast.LENGTH_SHORT).show()
        }
    }

    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (result != RESULT_OK || data == null) return
        when (code) {
            REQ_PICK -> {
                val uris = mutableListOf<Uri>()
                data.data?.let { uris.add(it) }
                data.clipData?.let { clip ->
                    // Pass 22: a clip item can carry text/html with
                    // no URI; one null used to fail the whole pick.
                    for (i in 0 until clip.itemCount) {
                        clip.getItemAt(i).uri?.let { uris.add(it) }
                    }
                }
                submitBackground {
                  try {
                    val picked = store.pickedTracks()
                    // Release persisted grants nothing references
                    // before taking new ones: Android caps them
                    // (512/app), and stale grants from older builds
                    // would eventually make takePersistableUri-
                    // Permission fail, so new picks would silently
                    // stop surviving a reboot (LibraryLogic).
                    try {
                        val referenced = HashSet<String>()
                        picked.forEach { referenced.add(it.uri) }
                        referenced.addAll(store.favorites())
                        store.playlists().forEach { referenced.addAll(it.trackUris) }
                        store.lastTrack()?.let { referenced.add(it.uri) }
                        uris.forEach { referenced.add(it.toString()) }
                        val granted = contentResolver.persistedUriPermissions
                            .filter { it.isReadPermission }
                            .map { it.uri.toString() }
                        LibraryLogic.stalePersistedGrants(granted, referenced)
                            .forEach { stale ->
                                try {
                                    contentResolver.releasePersistableUriPermission(
                                        Uri.parse(stale),
                                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                                    )
                                } catch (_: Exception) {
                                }
                            }
                    } catch (_: Exception) {
                    }
                    // HashSet membership: picking many files into a
                    // large picked library was O(picked x picked).
                    val pickedUris = picked.map { it.uri }.toHashSet()
                    uris.forEach { uri ->
                        try {
                            contentResolver.takePersistableUriPermission(
                                uri, Intent.FLAG_GRANT_READ_URI_PERMISSION,
                            )
                        } catch (_: Exception) {
                        }
                        if (pickedUris.add(uri.toString())) {
                            picked.add(trackFromUri(uri))
                        }
                    }
                    store.savePickedTracks(picked)
                    handler.post { if (isDestroyed) return@post; if (hasPermission) scanLibrary() else {
                        setLibrary(pickedOnlyLibrary(picked))
                        refreshList()
                    } }
                  } catch (_: Throwable) {
                    // Pass 19: a failure mid-pick (grant handling,
                    // metadata probe, save) used to vanish silently
                    // — picks lost with no feedback and no refresh.
                    handler.post {
                        if (!isDestroyed) {
                            Toast.makeText(this, str.unplayable, Toast.LENGTH_SHORT).show()
                            if (hasPermission) scanLibrary() else refreshList()
                        }
                    }
                  }
                }
            }
            REQ_IMPORT -> data.data?.let { uri -> importM3u(uri) }
            REQ_EXPORT -> data.data?.let { uri -> exportM3u(uri) }
        }
    }

    private fun trackFromUri(uri: Uri): Track {
        var name = uri.lastPathSegment ?: "Unknown"
        var size = 0L
        try {
            contentResolver.query(uri, null, null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val nameI = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeI = c.getColumnIndex(OpenableColumns.SIZE)
                    if (nameI >= 0) c.getString(nameI)?.let { name = it }
                    if (sizeI >= 0 && !c.isNull(sizeI)) size = c.getLong(sizeI)
                }
            }
        } catch (_: Exception) {
        }
        // Pass 20: same label rules as the MediaStore scan
        // (LibraryLogic.mediaTitle/mediaLabel). The hand-rolled
        // version kept "<UNKNOWN>" (any other casing) as a literal
        // artist/album/genre, turned a ".mp3" display name into
        // the title ".mp3", and kept the document path when the
        // display-name query failed.
        var title = LibraryLogic.mediaTitle(null, name)
        var artist = ""
        var album = ""
        var albumArtist = ""
        var genre = ""
        var duration = 0L
        val retriever = MediaMetadataRetriever()
        try {
            retriever.setDataSource(this, uri)
            title = LibraryLogic.mediaTitle(
                retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_TITLE),
                name,
            )
            // Album was never read for SAF picks, so album search
            // (and the notification album) silently missed them.
            artist = LibraryLogic.mediaLabel(
                retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ARTIST),
            ).ifEmpty {
                LibraryLogic.mediaLabel(
                    retriever.extractMetadata(
                        MediaMetadataRetriever.METADATA_KEY_ALBUMARTIST,
                    ),
                )
            }
            album = LibraryLogic.mediaLabel(
                retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ALBUM),
            )
            // Search-only metadata, same as the MediaStore scan.
            albumArtist = LibraryLogic.mediaLabel(
                retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ALBUMARTIST),
            )
            genre = LibraryLogic.mediaLabel(
                retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_GENRE),
            )
            duration = (retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.toLongOrNull() ?: 0).coerceIn(0, 30L * 24 * 3600 * 1000)
        } catch (_: Exception) {
        } finally {
            try { retriever.release() } catch (_: Exception) {}
        }
        return Track(
            uri.toString(),
            LibraryLogic.cleanLabel(title).ifEmpty { "Unknown" },
            LibraryLogic.cleanLabel(artist),
            LibraryLogic.cleanLabel(album),
            duration,
            size.coerceAtLeast(0),
            System.currentTimeMillis() / 1000,
            LibraryLogic.cleanLabel(albumArtist),
            LibraryLogic.cleanLabel(genre),
        )
    }

    // ------------------------------------------------------------- list
    private fun visibleTracks(): List<Track> {
        val base = when {
            tab == "favorites" -> library.filter { it.uri in favorites }
            tab == "playlists" && openPlaylist != null ->
                openPlaylist!!.trackUris.mapNotNull { libraryByUri[it] }
            else -> library
        }
        // Normalized search + sort over the cached keys; an open
        // playlist keeps its own order while no search is active.
        return LibraryLogic.filterAndSort(
            base = base,
            query = query,
            sortMode = store.sortMode,
            preserveOrderWhenUnfiltered = tab == "playlists" && openPlaylist != null,
            keys = { keysFor(it) },
        )
    }

    /**
     * Restore a captured scroll position once the list actually has
     * that many rows (the library scan may still be running at
     * restore time; applying early would clamp to the top and lose
     * the position for good).
     */
    private fun applyPendingScroll(rowCount: Int) {
        if (pendingScrollPos <= 0) {
            pendingScrollPos = -1
            return
        }
        if (rowCount > pendingScrollPos) {
            listView.setSelectionFromTop(pendingScrollPos, pendingScrollOffset)
            pendingScrollPos = -1
        } else if (!scanning && rowCount > 0) {
            // Pass 21: the list is final and shorter than the
            // captured position (library shrank, search narrowed
            // it) — forget the restore instead of jumping to it
            // much later when an unrelated longer list appears.
            // While a scan is still running (or no rows have
            // loaded at all yet) the rows may yet grow past the
            // position, so it is kept then.
            pendingScrollPos = -1
        }
    }

    /** Sort applies to songs, not to the playlist list itself. */
    private fun updateSortSpinnerEnabled() {
        val spinner = sortSpinner ?: return
        spinner.isEnabled =
            LibraryLogic.sortControlEnabled(tab, openPlaylist != null)
        spinner.alpha = if (spinner.isEnabled) 1f else 0.4f
    }

    private fun refreshList() {
        if (!::listView.isInitialized) return
        // Pass 28: deleting the open playlist lands back on the
        // playlist list via refreshList alone; without this the
        // sort spinner stayed enabled over a list it cannot sort.
        updateSortSpinnerEnabled()
        if (tab == "playlists" && openPlaylist == null) {
            displayed = emptyList()
            trackAdapter = null
            countLabel.setOnClickListener(null)
            countLabel.isFocusable = false
            countLabel.contentDescription = null
            // Search filters playlists by name here (it used to be a
            // dead control on this screen), with the same normalized
            // matching as track search.
            filteredPlaylists =
                LibraryLogic.filterPlaylistsByName(playlists, query, playlistNameKeys)
            countLabel.text = if (filteredPlaylists.isEmpty() &&
                query.isNotEmpty()
            ) {
                // A name search matching nothing must not look
                // like the playlists were deleted (pass 28).
                "0 ${str.playlists} · ${str.noPlaylistMatches}"
            } else {
                "${filteredPlaylists.size} ${str.playlists}"
            }
            // Reuse the adapter in place (like TrackAdapter): a fresh
            // adapter per refresh relayouts the list and loses scroll,
            // e.g. after renaming a playlist far down the list.
            val existingPlaylists = playlistAdapter
            if (existingPlaylists != null && listView.adapter === existingPlaylists) {
                existingPlaylists.notifyDataSetChanged()
            } else {
                val adapter = PlaylistAdapter()
                playlistAdapter = adapter
                listView.adapter = adapter
            }
            applyPendingScroll(filteredPlaylists.size + 1)
            listView.setOnItemClickListener { _, _, pos, _ ->
                if (pos == 0) {
                    showPlaylistActions(null)
                } else {
                    openPlaylist = filteredPlaylists.getOrNull(pos - 1)
                    store.openPlaylistId = openPlaylist?.id
                    pendingScrollPos = -1
                    buildUi(); refreshList(); refreshNowPlaying()
                }
            }
            listView.setOnItemLongClickListener { _, _, pos, _ ->
                if (pos > 0) filteredPlaylists.getOrNull(pos - 1)?.let { showPlaylistActions(it) }
                true
            }
            updatePermissionStatus()
            return
        }
        val newDisplayed = visibleTracks()
        countLabel.text = when {
            // The ⋮ affordance opens the playlist actions (rename,
            // export, add/remove, delete) from inside the playlist;
            // previously rename was only reachable by long-pressing
            // the playlist row in the list behind this screen.
            openPlaylist != null ->
                "${openPlaylist!!.name} · ${newDisplayed.size} ${str.songs}  ⋮"
            else -> "${newDisplayed.size} ${str.songsOnDevice}"
        }
        countLabel.contentDescription = openPlaylist?.let {
            "${it.name} · ${newDisplayed.size} ${str.songs} — ${str.playlistActions}"
        }
        // The ⋮ affordance must be reachable by keyboard/D-pad too,
        // not only by touch/TalkBack.
        countLabel.isFocusable = openPlaylist != null
        countLabel.setOnClickListener(
            if (openPlaylist != null) {
                { openPlaylist?.let { showPlaylistActions(it) } }
            } else {
                null
            },
        )
        val existing = trackAdapter
        if (existing != null && listView.adapter === existing &&
            newDisplayed.size == displayed.size &&
            newDisplayed.indices.all { newDisplayed[it].uri == displayed[it].uri }
        ) {
            // Same rows in the same order: update in place instead of
            // swapping the adapter. Swapping adapters on every state
            // change / library rescan relayouts the list, so a tap can
            // land on the row below the one the user aimed at.
            displayed = newDisplayed
            existing.update(newDisplayed)
        } else {
            displayed = newDisplayed
            val adapter = TrackAdapter(displayed)
            trackAdapter = adapter
            // Preserve scroll across adapter swaps (e.g. un-favouriting
            // in Favorites used to jump back to the top).
            val firstVisible = listView.firstVisiblePosition
            val topOffset = listView.getChildAt(0)?.top ?: 0
            listView.adapter = adapter
            if (firstVisible > 0) listView.setSelectionFromTop(firstVisible, topOffset)
        }
        applyPendingScroll(newDisplayed.size)
        // Single authoritative click path: ListView computes the tapped
        // position from the touch at click time; we resolve the track
        // identity from the current displayed list. Rows themselves are
        // NOT clickable (a second row-level listener capturing bind-time
        // position/list could fire with stale data and play the wrong
        // song).
        listView.setOnItemClickListener { _, _, pos, _ ->
            // pos is authoritative (indexOfFirst would jump to the
            // first copy of a duplicated track in a playlist).
            if (displayed.getOrNull(pos) != null) playTracks(displayed, pos)
        }
        listView.setOnItemLongClickListener { _, _, pos, _ ->
            displayed.getOrNull(pos)?.let { showTrackActions(it, pos) }
            true
        }
        updatePermissionStatus()
    }

    private class TrackHolder(
        val row: LinearLayout,
        val title: TextView,
        val subtitle: TextView,
        val heart: ImageButton,
    ) {
        // Track currently bound (heart tap resolves against this,
        // so the click listener is installed once at row creation
        // instead of allocating a capturing lambda per bind).
        var boundTrack: Track? = null
        // Style state already applied to this recycled row: the
        // row background/title colour/typeface are a pure function
        // of isCurrent, and the heart tint of isFavorite, so a
        // rebind in the same state must not re-allocate a
        // GradientDrawable/ColorStateList or invalidate for them.
        // Rows are created in the plain (non-current) style, hence
        // false; a configuration change rebuilds the whole UI and
        // its rows, so cached dp sizes can never go stale.
        var currentStyled = false
        var favoriteStyled: Boolean? = null
    }

    /** "a · b · c" over the non-blank parts, no intermediate list. */
    private fun joinSubtitle(a: String, b: String, c: String, d: String): String {
        val out = StringBuilder(a.length + b.length + c.length + d.length + 9)
        if (a.isNotBlank()) out.append(a)
        if (b.isNotBlank()) { if (out.isNotEmpty()) out.append(" · "); out.append(b) }
        if (c.isNotBlank()) { if (out.isNotEmpty()) out.append(" · "); out.append(c) }
        if (d.isNotBlank()) { if (out.isNotEmpty()) out.append(" · "); out.append(d) }
        return out.toString()
    }

    private inner class TrackAdapter(private var tracks: List<Track>) : BaseAdapter() {
        fun update(newTracks: List<Track>) {
            tracks = newTracks
            notifyDataSetChanged()
        }
        override fun getCount() = if (tracks.isEmpty()) 1 else tracks.size
        override fun getItem(pos: Int) = tracks.getOrNull(pos)
        override fun getItemId(pos: Int) = pos.toLong()
        override fun getItemViewType(pos: Int) = if (tracks.isEmpty()) 0 else 1
        override fun getViewTypeCount() = 2
        override fun getView(pos: Int, convertView: View?, parent: ViewGroup?): View {
            if (tracks.isEmpty()) {
                val emptyLabel = (convertView as? TextView) ?: label("", 15f, textDim).apply {
                    setPadding(dp(20), dp(36), dp(20), dp(36))
                    gravity = Gravity.CENTER
                    setLineSpacing(0f, 1.35f)
                }
                emptyLabel.text = when {
                    !hasPermission && library.isEmpty() -> str.permissionBody
                    query.isNotEmpty() -> str.noMatches
                    // Favorites/playlist with entries that are all
                    // currently unavailable are not "empty".
                    tab == "favorites" ->
                        if (favorites.isEmpty()) str.noFavorites
                        else str.tracksUnavailable
                    openPlaylist != null ->
                        if (openPlaylist!!.trackUris.isEmpty()) str.playlistEmpty
                        else str.tracksUnavailable
                    else -> str.emptyLibrary
                }
                return emptyLabel
            }
            // Pass 28: a stale position after the list shrank
            // (un-favourite / remove while rows are on screen)
            // must not crash the bind; QueueAdapter already
            // resolved its rows this way.
            val track = tracks.getOrNull(pos)
                ?: return label("", 15f, textDim)
            // Recycle rows (large libraries scroll without allocating a
            // fresh view tree per row); every field and the heart
            // listener are rebound below, so no stale track can leak.
            val holder: TrackHolder
            val wrapper: LinearLayout
            val existing = convertView?.tag as? TrackHolder
            if (convertView is LinearLayout && existing != null) {
                wrapper = convertView
                holder = existing
            } else {
                val row = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    background = rounded(card, 14)
                    // Relative: physical left/right padding put the
                    // wide pad on the heart side in RTL.
                    setPaddingRelative(dp(14), dp(10), dp(8), dp(10))
                    layoutParams = ViewGroup.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                    )
                }
                val texts = LinearLayout(this@MainActivity).apply { orientation = LinearLayout.VERTICAL }
                val titleView = label("", 16f, textMain).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                val subtitleView = label("", 12f, textDim).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                texts.addView(titleView)
                texts.addView(subtitleView)
                row.addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
                val heart = ImageButton(this@MainActivity).apply {
                    isFocusable = false
                    isFocusableInTouchMode = false
                    setImageResource(R.drawable.ic_heart)
                    contentDescription = str.favorites
                    scaleType = ImageView.ScaleType.CENTER_INSIDE
                    setPadding(dp(14), dp(14), dp(14), dp(14))
                    background = focusableRounded(Color.TRANSPARENT, 20, Color.TRANSPARENT)
                }
                row.addView(heart, LinearLayout.LayoutParams(dp(52), dp(52)))
                // Row is deliberately NOT clickable: the ListView item-click
                // listener is the single authoritative tap path (position
                // resolved at click time). Only the heart button consumes
                // touches, and only within its own bounds.
                row.isClickable = false
                texts.isClickable = false
                wrapper = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.VERTICAL
                    setPadding(0, dp(4), 0, dp(4))
                    isClickable = false
                    isLongClickable = false
                    addView(row)
                }
                holder = TrackHolder(row, titleView, subtitleView, heart)
                wrapper.tag = holder
                // Installed once; resolves the row's currently bound
                // track at tap time (never a stale captured track).
                holder.heart.setOnClickListener {
                    val bound = holder.boundTrack ?: return@setOnClickListener
                    if (bound.uri in favorites) favorites.remove(bound.uri)
                    else favorites.add(bound.uri)
                    store.saveFavorites(favorites)
                    // Outside Favorites the rows/order/count cannot
                    // change — only this heart flips — so rebind in
                    // place instead of re-filtering + re-sorting the
                    // whole library on the main thread per heart tap.
                    // In Favorites the row itself may leave the list.
                    if (tab == "favorites") refreshList()
                    else trackAdapter?.notifyDataSetChanged()
                }
            }
            holder.boundTrack = track
            val isCurrent = service?.currentTrack?.uri == track.uri
            if (holder.currentStyled != isCurrent) {
                holder.currentStyled = isCurrent
                holder.row.background =
                    rounded(card, 14, stroke = if (isCurrent) accent else cardStroke)
                holder.title.setTextColor(if (isCurrent) accent else textMain)
                holder.title.typeface =
                    if (isCurrent) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
            }
            holder.title.text = str.displayTitle(track.title)
            // Album is shown too, so an album search match is visible
            // as such instead of looking like a false positive.
            holder.subtitle.text = joinSubtitle(
                if (isCurrent) str.nowPlaying else "",
                track.artist,
                if (track.album.isNotBlank() && track.album != track.artist) {
                    track.album
                } else {
                    ""
                },
                // Unknown duration is not a 0:00 song (pass 21).
                if (track.durationMs > 0) LibraryLogic.formatTime(track.durationMs) else "",
            )
            val isFavorite = track.uri in favorites
            holder.heart.isSelected = isFavorite
            holder.heart.contentDescription =
                "${if (isFavorite) str.removeFavorite else str.addFavorite}: ${str.displayTitle(track.title)}"
            if (holder.favoriteStyled != isFavorite) {
                holder.favoriteStyled = isFavorite
                holder.heart.imageTintList =
                    if (isFavorite) heartTintFavorite else heartTintPlain
            }
            return wrapper
        }
    }

    private class PlaylistHolder(
        val title: TextView,
        val subtitle: TextView,
        val playButton: ImageButton,
        val shuffleButton: ImageButton,
        val importButton: Button,
    ) {
        // Playlist currently bound (null on the "+ New playlist"
        // row); button listeners are installed once at row creation
        // and resolve this at tap time, like TrackHolder.boundTrack.
        var boundPlaylist: Playlist? = null
    }

    private inner class PlaylistAdapter : BaseAdapter() {
        override fun getCount() = filteredPlaylists.size + 1
        override fun getItem(pos: Int) = filteredPlaylists.getOrNull(pos - 1)
        override fun getItemId(pos: Int) = pos.toLong()
        override fun getView(pos: Int, convertView: View?, parent: ViewGroup?): View {
            // Recycled rows like TrackAdapter: no fresh view tree or
            // button allocation per row while scrolling.
            val holder: PlaylistHolder
            val wrapper: LinearLayout
            val existing = convertView?.tag as? PlaylistHolder
            if (convertView is LinearLayout && existing != null) {
                wrapper = convertView
                holder = existing
            } else {
                val row = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    background = rounded(card, 14)
                    setPaddingRelative(dp(14), dp(10), dp(10), dp(10))
                    minimumHeight = dp(68)
                }
                val texts = LinearLayout(this@MainActivity).apply { orientation = LinearLayout.VERTICAL }
                val titleView = label("", 17f, textMain, bold = true).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                val subtitleView = label("", 12f, textDim).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                texts.addView(titleView)
                texts.addView(subtitleView)
                row.addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
                // Capped so the long FA import label wraps inside
                // the row instead of squeezing the playlist name
                // to nothing / overflowing on narrow screens.
                val importBtn = pillButton(str.importM3u).apply {
                    setPadding(dp(10), dp(6), dp(10), dp(6))
                    maxWidth = dp(132)
                }
                row.addView(importBtn)
                val playBtn = iconButton(R.drawable.ic_play, str.play)
                row.addView(playBtn, LinearLayout.LayoutParams(dp(52), dp(52)).apply { marginStart = dp(6) })
                val shuffleBtn = iconButton(R.drawable.ic_shuffle, str.shufflePlay)
                row.addView(shuffleBtn, LinearLayout.LayoutParams(dp(52), dp(52)).apply { marginStart = dp(6) })
                wrapper = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.VERTICAL
                    setPadding(0, dp(4), 0, dp(4))
                    addView(row)
                }
                holder = PlaylistHolder(titleView, subtitleView, playBtn, shuffleBtn, importBtn)
                wrapper.tag = holder
                holder.importButton.setOnClickListener {
                    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        type = "*/*"
                        addCategory(Intent.CATEGORY_OPENABLE)
                    }
                    try { startActivityForResult(intent, REQ_IMPORT) } catch (_: Exception) {}
                }
                holder.playButton.setOnClickListener {
                    holder.boundPlaylist?.let { playPlaylist(it, shuffle = false) }
                }
                holder.shuffleButton.setOnClickListener {
                    holder.boundPlaylist?.let { playPlaylist(it, shuffle = true) }
                }
            }
            if (pos == 0) {
                holder.boundPlaylist = null
                holder.title.text = "+  ${str.newPlaylist}"
                holder.title.setTextColor(accent)
                holder.subtitle.visibility = View.GONE
                holder.playButton.visibility = View.GONE
                holder.shuffleButton.visibility = View.GONE
                holder.importButton.visibility = View.VISIBLE
                holder.importButton.text = str.importM3u
            } else {
                val p = filteredPlaylists.getOrNull(pos - 1)
                if (p == null) {
                    // Stale position after the list shrank (delete
                    // while rows are on screen): blank, never crash.
                    holder.boundPlaylist = null
                    holder.title.text = ""
                    holder.subtitle.visibility = View.GONE
                    holder.playButton.visibility = View.GONE
                    holder.shuffleButton.visibility = View.GONE
                    holder.importButton.visibility = View.GONE
                    return wrapper
                }
                holder.boundPlaylist = p
                holder.title.text = p.name
                holder.title.setTextColor(textMain)
                holder.subtitle.visibility = View.VISIBLE
                holder.subtitle.text = "${p.trackUris.size} ${str.songs}"
                holder.importButton.visibility = View.GONE
                holder.playButton.visibility = View.VISIBLE
                holder.shuffleButton.visibility = View.VISIBLE
                holder.playButton.contentDescription = "${str.play}: ${p.name}"
                holder.shuffleButton.contentDescription = "${str.shufflePlay}: ${p.name}"
            }
            return wrapper
        }
    }

    private fun playPlaylist(p: Playlist, shuffle: Boolean) {
        val tracks = p.trackUris.mapNotNull { libraryByUri[it] }
        if (tracks.isEmpty()) {
            // Non-empty playlist, nothing reachable (permission
            // revoked / files missing): not "empty".
            val message = if (p.trackUris.isEmpty()) str.playlistEmpty
                else str.tracksUnavailable
            Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
            return
        }
        playTracks(tracks, 0, shufflePlay = shuffle)
    }

    // ------------------------------------------------------------ queue
    /**
     * Queue (up-next) view: the actual play order — shuffle order
     * when shuffling — rotated so the current track is first and
     * everything after it is what will really play next, wrapping
     * around. Tapping a row jumps to it (paused stays paused);
     * tapping the current row restarts it. Rows are keyed by
     * play-order position, not URI, so a duplicated track highlights
     * only the copy that is actually playing.
     */
    private fun queueRows(): List<LibraryLogic.QueueRow> {
        val svc = service ?: return emptyList()
        return LibraryLogic.queueUpNext(
            svc.playOrderSnapshot, svc.orderPosition, svc.queue.size,
        )
    }

    private fun refreshQueueHeader() {
        val svc = service
        queueHeader?.text = if (svc == null) "" else buildString {
            append("${svc.queue.size} ${str.songs}")
            if (svc.shuffle) append(" · ${str.shufflePlay}: ${str.on}")
            if (svc.repeat) append(" · ${str.repeat}: ${str.on}")
        }
    }

    private inner class QueueAdapter : BaseAdapter() {
        // Cached snapshot: recomputing the rotation per row would be
        // O(queue^2) at 10k tracks. Refreshed on every state change
        // via notifyDataSetChanged; taps resolve against the rows
        // the user actually saw, even if auto-advance raced the tap.
        var rows: List<LibraryLogic.QueueRow> = queueRows()
            private set

        override fun notifyDataSetChanged() {
            rows = queueRows()
            super.notifyDataSetChanged()
        }

        override fun getCount() = rows.size
        override fun getItem(pos: Int) = rows.getOrNull(pos)
        override fun getItemId(pos: Int) = pos.toLong()
        override fun getView(pos: Int, convertView: View?, parent: ViewGroup?): View {
            val svc = service
            val row = rows.getOrNull(pos)
            val track = if (svc != null && row != null) {
                svc.queue.getOrNull(row.queueIndex)
            } else {
                null
            }
            val holder: TrackHolder
            val wrapper: LinearLayout
            val existing = convertView?.tag as? TrackHolder
            if (convertView is LinearLayout && existing != null) {
                wrapper = convertView
                holder = existing
            } else {
                val inner = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    background = rounded(card, 14)
                    setPadding(dp(14), dp(10), dp(14), dp(10))
                    minimumHeight = dp(56)
                    isClickable = false
                }
                val texts = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.VERTICAL
                }
                val titleView = label("", 16f, textMain).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                val subtitleView = label("", 12f, textDim).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }
                texts.addView(titleView)
                texts.addView(subtitleView)
                inner.addView(
                    texts,
                    LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
                )
                // TrackHolder's heart slot is unused in queue rows
                // (never added to the view tree).
                val badge = ImageButton(this@MainActivity).apply {
                    visibility = View.GONE
                }
                wrapper = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.VERTICAL
                    setPadding(dp(16), dp(4), dp(16), dp(4))
                    isClickable = false
                    isLongClickable = false
                    addView(inner)
                }
                holder = TrackHolder(inner, titleView, subtitleView, badge)
                wrapper.tag = holder
            }
            val isCurrent = row?.offset == 0
            if (holder.currentStyled != isCurrent) {
                holder.currentStyled = isCurrent
                holder.row.background =
                    rounded(card, 14, stroke = if (isCurrent) accent else cardStroke)
                holder.title.setTextColor(if (isCurrent) accent else textMain)
                holder.title.typeface =
                    if (isCurrent) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
            }
            holder.title.text = track?.let { str.displayTitle(it.title) } ?: ""
            holder.subtitle.text = joinSubtitle(
                if (isCurrent) str.nowPlaying else "",
                track?.artist ?: "",
                track?.takeIf { it.durationMs > 0 }
                    ?.let { LibraryLogic.formatTime(it.durationMs) } ?: "",
                "",
            )
            return wrapper
        }
    }

    private fun showQueue() {
        val svc = service
        if (svc == null) {
            Toast.makeText(this, str.preparing, Toast.LENGTH_SHORT).show()
            return
        }
        if (svc.queue.isEmpty()) {
            Toast.makeText(this, str.queueEmpty, Toast.LENGTH_SHORT).show()
            return
        }
        val header = label("", 12f, textDim).apply {
            setPadding(dp(16), dp(4), dp(16), dp(8))
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        }
        queueHeader = header
        refreshQueueHeader()
        val adapter = QueueAdapter()
        queueAdapter = adapter
        val queueList = ListView(this).apply {
            divider = null
            setBackgroundColor(Color.TRANSPARENT)
            this.adapter = adapter
            selector = listSelector()
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                // Fixed 420 dp (and the old 240 dp floor) overflowed
                // short landscape/split screens at large font scales;
                // LifecycleLogic caps by height and dialog chrome.
                dp(
                    LifecycleLogic.queueDialogHeightDp(
                        resources.configuration.screenHeightDp,
                        resources.configuration.fontScale,
                    ),
                ),
            )
            setOnItemClickListener { _, _, pos, _ ->
                val row = adapter.rows.getOrNull(pos) ?: return@setOnItemClickListener
                // Jump by play-order position of the row the user
                // saw (adapter snapshot), not a re-rotation that an
                // auto-advance between render and tap would shift.
                service?.jumpToOrderPosition(row.orderPos)
                queueDialog?.dismiss()
            }
        }
        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(header)
            addView(queueList)
        }
        val dialog = AlertDialog.Builder(this)
            .setTitle(str.upNext)
            .setView(content)
            .setNegativeButton(str.cancel, null)
            .create()
        dialog.setOnShowListener {
            dialog.window?.decorView?.layoutDirection =
                if (str.fa) View.LAYOUT_DIRECTION_RTL else View.LAYOUT_DIRECTION_LTR
            dialog.window?.setBackgroundDrawable(rounded(bg, 20))
        }
        dialog.setOnDismissListener {
            if (queueDialog === dialog) {
                queueDialog = null
                queueAdapter = null
                queueHeader = null
            }
        }
        queueDialog = dialog
        dialog.show()
    }

    private fun showTrackActions(track: Track, displayedPos: Int = -1) {
        // Index-based actions: option labels are localized and must
        // never double as identity.
        val actions = mutableListOf<Pair<String, () -> Unit>>(
            str.addToPlaylist to { showAddToPlaylist(track) },
            // The heart is the only other favorite path and it is not
            // D-pad focusable inside the list; offer it here too.
            (if (track.uri in favorites) str.removeFavorite else str.addFavorite) to {
                if (track.uri in favorites) favorites.remove(track.uri)
                else favorites.add(track.uri)
                store.saveFavorites(favorites)
                refreshList()
            },
        )
        if (openPlaylist != null) {
            // Reorder is only offered in the playlist's own order
            // (no search, Title sort — the preserve-order view);
            // moving a row in a searched/sorted view would move a
            // different neighbour than the one on screen.
            val canonicalOrder = query.isEmpty() && store.sortMode == "title"
            if (canonicalOrder && displayedPos > 0) {
                actions.add(str.moveUp to { movePlaylistTrack(displayedPos, -1) })
            }
            if (canonicalOrder && displayedPos in 0 until displayed.lastIndex) {
                actions.add(str.moveDown to { movePlaylistTrack(displayedPos, +1) })
            }
            if (!canonicalOrder) {
                actions.add(str.reorderHint to {
                    Toast.makeText(this, str.reorderHint, Toast.LENGTH_LONG).show()
                })
            }
            actions.add(str.removeFromPlaylist to {
                // Remove the exact copy long-pressed, not the
                // first copy: count same-URI rows up to it in
                // the displayed list, remove that occurrence.
                val playlist = openPlaylist
                if (playlist != null) {
                    val occurrence = if (displayedPos >= 0) {
                        displayed.take(displayedPos + 1).count { it.uri == track.uri } - 1
                    } else {
                        0
                    }
                    var seen = -1
                    val index = playlist.trackUris.indexOfFirst {
                        it == track.uri && ++seen == occurrence
                    }
                    if (index >= 0) playlist.trackUris.removeAt(index)
                    else playlist.trackUris.remove(track.uri)
                }
                store.savePlaylists(playlists)
                refreshList()
            })
        }
        AlertDialog.Builder(this)
            .setTitle(
                if (track.artist.isBlank()) str.displayTitle(track.title)
                else "${str.displayTitle(track.title)} — ${track.artist}",
            )
            .setItems(actions.map { it.first }.toTypedArray()) { _, which ->
                actions.getOrNull(which)?.second?.invoke()
            }
            .showLocalized()
    }

    /**
     * Move the displayed playlist row at [displayedPos] one place
     * up/down. Unavailable tracks hidden from the UI keep their
     * underlying slot (LibraryLogic.reorderPlaylistUris); the new
     * order is persisted at once and the moved row is kept on
     * screen instead of scrolling away under the user's finger.
     */
    private fun movePlaylistTrack(displayedPos: Int, delta: Int) {
        val playlist = openPlaylist ?: return
        val reordered = LibraryLogic.reorderPlaylistUris(
            playlist.trackUris,
            displayed.map { it.uri },
            displayedPos,
            delta,
        ) ?: return
        playlist.trackUris.clear()
        playlist.trackUris.addAll(reordered)
        store.savePlaylists(playlists)
        refreshList()
        val newPos = displayedPos + delta
        if (newPos < listView.firstVisiblePosition ||
            newPos > listView.lastVisiblePosition
        ) {
            listView.setSelection(newPos)
        }
    }

    private fun showAddToPlaylist(track: Track) {
        if (playlists.isEmpty()) {
            showPlaylistActions(null, thenAdd = track)
            return
        }
        AlertDialog.Builder(this)
            .setTitle(str.addToPlaylist)
            .setItems(
                playlists.map { "${it.name} · ${it.trackUris.size} ${str.songs}" }
                    .toTypedArray(),
            ) { _, which ->
                // Guarded: the list may have shrunk since the
                // dialog was built (pass 28).
                playlists.getOrNull(which)?.let { p ->
                    if (track.uri !in p.trackUris) {
                        p.trackUris.add(track.uri)
                        store.savePlaylists(playlists)
                    }
                    Toast.makeText(this, "${p.name} · ${p.trackUris.size} ${str.songs}", Toast.LENGTH_SHORT).show()
                }
            }
            .showLocalized()
    }

    private fun playlistNameInput(initial: String): EditText =
        EditText(this).apply {
            hint = str.playlistName
            // User content: an English name in the FA/RTL dialog
            // (or a Persian name in EN) aligns by its own first
            // strong character instead of the dialog direction.
            textDirection = View.TEXT_DIRECTION_FIRST_STRONG
            gravity = Gravity.START or Gravity.CENTER_VERTICAL
            setSingleLine()
            if (initial.isNotEmpty()) {
                setText(initial)
                setSelection(0, initial.length)
            }
        }

    private fun showPlaylistActions(existing: Playlist?, thenAdd: Track? = null) {
        if (existing == null) {
            val input = playlistNameInput("")
            AlertDialog.Builder(this)
                .setTitle(str.newPlaylist)
                .setView(input)
                .setPositiveButton(str.create) { _, _ ->
                    // Empty name gets the desktop default ("Playlist N")
                    // instead of silently doing nothing.
                    val name = LibraryLogic.cleanPlaylistName(input.text.toString())
                        .ifEmpty {
                            LibraryLogic.defaultPlaylistName(
                                playlists.map { it.name }, str.playlistDefault,
                            )
                        }
                    val p = Playlist(name = name)
                    thenAdd?.let { p.trackUris.add(it.uri) }
                    playlists.add(p)
                    store.savePlaylists(playlists)
                    openPlaylist = p
                    store.openPlaylistId = p.id
                    tab = "playlists"
                    buildUi(); refreshList(); refreshNowPlaying()
                }
                .setNegativeButton(str.cancel, null)
                .showLocalized()
            return
        }
        val options = mutableListOf(
            str.play, str.shufflePlay, str.addRemoveSongs, str.rename, str.exportM3u, str.delete,
        )
        // Playlist-list reorder, only in the unfiltered list (a
        // name search would hide the real neighbours). Indices are
        // resolved against the live list at tap time by id.
        val playlistIndex = playlists.indexOfFirst { it.id == existing.id }
        if (query.isEmpty() && playlistIndex > 0) options.add(str.moveUp)
        if (query.isEmpty() && playlistIndex in 0 until playlists.lastIndex) {
            options.add(str.moveDown)
        }
        AlertDialog.Builder(this)
            .setTitle(existing.name)
            .setItems(options.toTypedArray()) { _, which ->
                when (which) {
                    0 -> playPlaylist(existing, shuffle = false)
                    1 -> playPlaylist(existing, shuffle = true)
                    2 -> showAddRemoveSongs(existing)
                    3 -> {
                        val input = playlistNameInput(existing.name)
                        AlertDialog.Builder(this)
                            .setTitle(str.rename)
                            .setView(input)
                            .setPositiveButton(str.save) { _, _ ->
                                // Empty rename keeps the old name (never
                                // a nameless playlist); refreshList also
                                // updates the open-playlist header and
                                // the search-filtered list in place.
                                val name = LibraryLogic.cleanPlaylistName(input.text.toString())
                                if (name.isNotEmpty() && name != existing.name) {
                                    existing.name = name
                                    playlistNameKeys.remove(existing.id)
                                    store.savePlaylists(playlists)
                                    refreshList()
                                }
                            }
                            .setNegativeButton(str.cancel, null)
                            .showLocalized()
                    }
                    4 -> {
                        pendingExport = existing
                        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                            type = "audio/x-mpegurl"
                            putExtra(Intent.EXTRA_TITLE, "${LibraryLogic.sanitizeExportName(existing.name, str.playlistDefault)}.m3u")
                            addCategory(Intent.CATEGORY_OPENABLE)
                        }
                        try { startActivityForResult(intent, REQ_EXPORT) } catch (_: Exception) {}
                    }
                    5 -> AlertDialog.Builder(this)
                        .setTitle(str.deleteConfirm)
                        .setMessage(existing.name)
                        .setPositiveButton(str.delete) { _, _ ->
                            playlists.remove(existing)
                            playlistNameKeys.remove(existing.id)
                            if (openPlaylist?.id == existing.id) {
                                openPlaylist = null
                                store.openPlaylistId = null
                            }
                            store.savePlaylists(playlists)
                            refreshList()
                        }
                        .setNegativeButton(str.cancel, null)
                        .showLocalized()
                    else -> {
                        val delta = when (options.getOrNull(which)) {
                            str.moveUp -> -1
                            str.moveDown -> +1
                            else -> 0
                        }
                        val from = playlists.indexOfFirst { it.id == existing.id }
                        val reordered = if (delta != 0) {
                            LibraryLogic.moved(playlists, from, delta)
                        } else {
                            null
                        }
                        if (reordered != null) {
                            playlists.clear()
                            playlists.addAll(reordered)
                            store.savePlaylists(playlists)
                            refreshList()
                        }
                    }
                }
            }
            .showLocalized()
    }

    private fun showAddRemoveSongs(p: Playlist) {
        // Snapshot: a library rescan while the dialog is open must not
        // shift checked[] onto different tracks (or out of bounds).
        // Title order (the raw library is MediaStore order with
        // picked tracks appended at the end, so picks used to be
        // stranded at the bottom of this list however they sorted).
        val snapshot = LibraryLogic.filterAndSort(
            library, "", "title", false,
        ) { keysFor(it) }
        val titles = snapshot.map {
            if (it.artist.isBlank()) str.displayTitle(it.title)
            else "${str.displayTitle(it.title)} — ${it.artist}"
        }.toTypedArray()
        // HashSet membership: `uri in p.trackUris` (a List) made this
        // O(library x playlist) on the UI thread — ~100M string
        // comparisons, a multi-second freeze, at 10k x 10k.
        val inPlaylist = p.trackUris.toHashSet()
        val checked = snapshot.map { it.uri in inPlaylist }.toBooleanArray()
        AlertDialog.Builder(this)
            .setTitle(str.addRemoveSongs)
            .setMultiChoiceItems(titles, checked) { _, which, isChecked ->
                checked[which] = isChecked
            }
            .setPositiveButton(str.save) { _, _ ->
                // Merge rules (order, unavailable tracks kept) live
                // in LibraryLogic.mergeAddRemove.
                val merged = LibraryLogic.mergeAddRemove(p.trackUris, snapshot, checked)
                p.trackUris.clear()
                p.trackUris.addAll(merged)
                store.savePlaylists(playlists)
                refreshList()
            }
            .setNegativeButton(str.cancel, null)
            .showLocalized()
    }

    private var pendingExport: Playlist? = null

    private fun exportM3u(uri: Uri) {
        val p = pendingExport ?: return
        pendingExport = null
        // Snapshot on the main thread: the background export must
        // not iterate the live playlist/library while the UI edits
        // them (concurrent modification / torn export).
        val urisSnapshot = p.trackUris.toList()
        val byUriSnapshot = libraryByUri
        submitBackground {
            try {
                val text = LibraryLogic.m3uExportText(urisSnapshot, byUriSnapshot)
                // A null stream is a failed export, not a success.
                // "wt" truncates: plain "w" on some SAF providers
                // leaves the tail of a longer previous export
                // behind, corrupting the re-imported playlist.
                val stream = contentResolver.openOutputStream(uri, "wt")
                    ?: throw IllegalStateException("openOutputStream returned null")
                // Explicit UTF-8 (the export text carries a BOM):
                // never depend on the platform default charset for
                // Persian/non-ASCII titles.
                stream.bufferedWriter(Charsets.UTF_8).use { w -> w.write(text) }
                handler.post { if (!isDestroyed) Toast.makeText(this, str.exportM3u, Toast.LENGTH_SHORT).show() }
            } catch (_: Throwable) {
                // Pass 19: an Error (e.g. OOM on a huge import)
                // must still tell the user, not die silently.
                handler.post { if (!isDestroyed) Toast.makeText(this, str.unplayable, Toast.LENGTH_SHORT).show() }
            }
        }
    }

    private fun importM3u(uri: Uri) {
        // Match against the library as it was when the user picked
        // the file, not whatever a concurrent rescan swaps in.
        val librarySnapshot = library
        val byUriSnapshot = libraryByUri
        submitBackground {
            try {
                // Bounded read (desktop parity): a huge/hostile file
                // must not OOM the import; entries are capped in
                // LibraryLogic.importM3uUris.
                val bytes = contentResolver.openInputStream(uri)?.use { input ->
                    val limit = 16 * 1024 * 1024
                    val buffer = ByteArray(limit + 1)
                    var read = 0
                    while (read <= limit) {
                        val n = input.read(buffer, read, buffer.size - read)
                        // A provider returning 0 with room left must
                        // not spin this loop (and the executor) forever.
                        if (n <= 0) break
                        read += n
                    }
                    buffer.copyOf(read.coerceAtMost(limit))
                } ?: throw IllegalStateException("openInputStream returned null")
                // Pass 19: a null stream is a failed import, not
                // an empty playlist with a "0 songs" success toast
                // (export already treated it that way).
                val uris = LibraryLogic.importM3uUris(
                    LibraryLogic.decodeM3uBytes(bytes), librarySnapshot, byUriSnapshot,
                ).toMutableList()
                // Name the playlist after the file (localized fallback)
                // instead of a hard-coded English "Imported".
                var displayName = ""
                try {
                    contentResolver.query(uri, null, null, null, null)?.use { c ->
                        if (c.moveToFirst()) {
                            val nameI = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            if (nameI >= 0) displayName = c.getString(nameI) ?: ""
                        }
                    }
                } catch (_: Exception) {
                }
                val playlistName = LibraryLogic.cleanPlaylistName(
                    displayName.substringBeforeLast('.'),
                ).ifEmpty { str.importedPlaylist }
                handler.post {
                    if (isDestroyed) return@post
                    val p = Playlist(name = playlistName, trackUris = uris)
                    playlists.add(p)
                    store.savePlaylists(playlists)
                    refreshList()
                    Toast.makeText(this, "${uris.size} ${str.songs}", Toast.LENGTH_SHORT).show()
                }
            } catch (_: Throwable) {
                // Pass 19: an Error (e.g. OOM on a huge import)
                // must still tell the user, not die silently.
                handler.post { if (!isDestroyed) Toast.makeText(this, str.unplayable, Toast.LENGTH_SHORT).show() }
            }
        }
    }

    // ------------------------------------------------------- sound studio
    /** Card container for a Sound Studio section (polished, DPI-safe). */
    private fun fxCard(parent: LinearLayout, title: String): LinearLayout {
        val cardView = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = rounded(card, 18)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }
        cardView.addView(label(title, 13f, accent, bold = true).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            setPadding(0, 0, 0, dp(8))
        })
        parent.addView(cardView)
        return cardView
    }

    /**
     * One Sound Studio slider: title + value on their own line, then a
     * full-width 48 dp slider. Fixed-width side labels clipped at
     * large font scales and in FA; this layout cannot clip.
     */
    private fun fxSlider(
        parent: LinearLayout, title: String, value: Float, min: Float, max: Float,
        format: (Float) -> String, a11yTitle: String = title,
        onChange: (Float) -> Unit,
    ): SeekBar {
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(4) }
        }
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(label(title, 14f, textMain, bold = true).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        })
        val valueLabel = label(format(value), 14f, accent, bold = true).apply {
            maxLines = 1
            gravity = Gravity.END
        }
        header.addView(valueLabel)
        column.addView(header)
        val slider = SeekBar(this).apply {
            contentDescription = "$a11yTitle: ${format(value)}"
            a11yState(format(value))
            this.max = 1000
            // Keyboard/D-pad: 1% of the range per press (0.24 dB EQ,
            // 1% width) instead of a 1/1000 crawl.
            keyProgressIncrement = 10
            progress = LibraryLogic.sliderProgress(value, min, max)
            progressTintList = ColorStateList.valueOf(accent)
            thumbTintList = ColorStateList.valueOf(accent)
            progressBackgroundTintList =
                ColorStateList.valueOf(Color.rgb(104, 108, 140))
            minimumHeight = dp(48)
            setPadding(dp(8), 0, dp(8), 0)
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(sb: SeekBar?, progress: Int, fromUser: Boolean) {
                    // No fromUser guard: TalkBack's ACTION_SET_PROGRESS
                    // arrives with fromUser=false and was dropped,
                    // desyncing the value from the slider position.
                    // (The initial position is set before this listener
                    // is attached, so nothing spurious fires.)
                    val v = min + (max - min) * progress / 1000f
                    valueLabel.text = format(v)
                    contentDescription = "$a11yTitle: ${format(v)}"
                    a11yState(format(v))
                    onChange(v)
                }
                override fun onStartTrackingTouch(sb: SeekBar?) {}
                override fun onStopTrackingTouch(sb: SeekBar?) {
                    // Flush the coalesced hardware apply at once so the
                    // final value is never left pending.
                    handler.removeCallbacks(applyFxRunnable)
                    service?.applyFx()
                }
            })
        }
        column.addView(slider)
        parent.addView(column)
        return slider
    }

    private var effectiveLabel: TextView? = null
    private var fxStatusLabel: TextView? = null

    /**
     * FX status banner, refreshed on every playback state change so
     * a track change while Sound Studio is open (auto-advance,
     * notification Next) cannot leave a stale "unavailable" /
     * "applies when playing" message over the new track.
     */
    private fun refreshFxStatusLabel() {
        val label = fxStatusLabel ?: return
        when {
            service?.currentTrack == null || service?.hasPlayer != true -> {
                label.text = str.fxAppliesWhenPlaying
                label.contentDescription = null
                label.setTextColor(textDim)
                label.visibility = View.VISIBLE
            }
            else -> {
                // Honest live state per stage on the current route
                // (speaker / wired / Bluetooth): ✓ attached and
                // controlled, – not needed by the current settings
                // (neutral sliders create no effect at all), ✗
                // needed but not controlled (attaching or failed),
                // so a dead effect never hides behind a slider and
                // a neutral setup never reads as "unavailable".
                val states = service?.fxStageStates().orEmpty()
                val needed = service?.fxStagesNeeded().orEmpty()
                fun mark(stage: TransitionLogic.FxStage) = when {
                    stage !in needed -> "–"
                    states[stage] == true -> "✓"
                    else -> "✗"
                }
                label.text = "${str.fxActive}: ${str.equalizer} " +
                    "${mark(TransitionLogic.FxStage.EQ)} · ${str.bass} " +
                    "${mark(TransitionLogic.FxStage.BASS)} · ${str.width} " +
                    "${mark(TransitionLogic.FxStage.VIRTUALIZER)} · Auto EQ " +
                    "${mark(TransitionLogic.FxStage.DYNAMICS)} · ${str.reverb} " +
                    mark(TransitionLogic.FxStage.REVERB_AUX)
                // TalkBack gets words, not ✓/–/✗ glyph names.
                fun word(stage: TransitionLogic.FxStage) = when {
                    stage !in needed -> str.off
                    states[stage] == true -> str.on
                    else -> str.unavailable
                }
                label.contentDescription = "${str.fxActive}: ${str.equalizer} " +
                    "${word(TransitionLogic.FxStage.EQ)} · ${str.bass} " +
                    "${word(TransitionLogic.FxStage.BASS)} · ${str.width} " +
                    "${word(TransitionLogic.FxStage.VIRTUALIZER)} · ${str.autoEq} " +
                    "${word(TransitionLogic.FxStage.DYNAMICS)} · ${str.reverb} " +
                    word(TransitionLogic.FxStage.REVERB_AUX)
                label.setTextColor(textDim)
                label.visibility = View.VISIBLE
            }
        }
    }

    private fun refreshEffectiveLabel() {
        val label = effectiveLabel ?: return
        val auto = store.autoEq
        val strength = store.autoStrength
        // Live values from the running DSP when a track is loaded
        // (Auto EQ correction is analysis-driven); static estimate
        // otherwise. The label must show what is actually audible.
        val svc = service
        val bass = svc?.effectiveBassDb
            ?: FxMath.effectiveBassDb(store.bassDb, auto, strength)
        val width = svc?.effectiveWidthPercent
            ?: FxMath.effectiveWidthPercent(store.widthPercent, auto, strength)
        val reverb = svc?.effectiveReverbPercent
            ?: FxMath.effectiveReverbPercent(store.reverbPercent, auto, strength)
        val eq = svc?.effectiveEqDb
            ?: FxMath.effectiveEqDb(store.eqDb, auto, strength)
        label.text = "${str.effectiveNow}: ${str.bass} ${"%+.1f".format(Locale.ROOT, bass)} dB" +
            " · ${str.width} ${kotlin.math.round(width).toInt()}%" +
            " · ${str.reverb} ${kotlin.math.round(reverb).toInt()}%\n" +
            "${str.equalizer}: " + eq.joinToString("  ") { "%+.1f".format(Locale.ROOT, it) } + " dB"
    }

    private fun showSoundStudio() {
        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(16), dp(16), dp(4))
            layoutDirection = if (str.fa) View.LAYOUT_DIRECTION_RTL else View.LAYOUT_DIRECTION_LTR
        }
        // Visible FX status: unavailable on this device, or applies
        // on play. Kept as a field so track changes refresh it live.
        fxStatusLabel = label("", 13f, accent).apply {
            setPadding(dp(4), 0, dp(4), dp(12))
        }
        content.addView(fxStatusLabel)
        // Re-apply on open so the audible state always matches the
        // sliders, whatever route/track changes happened since.
        service?.applyFx()
        refreshFxStatusLabel()

        // --- Auto EQ + automatic spatial card (prominent) ---
        val autoCard = fxCard(content, str.autoEq)
        val autoRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48)
        }
        val autoTexts = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        autoTexts.addView(label(str.autoEq, 17f, textMain, bold = true).apply { maxLines = 1 })
        autoTexts.addView(label(str.autoEqHint, 12f, textDim))
        autoRow.addView(autoTexts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        val spatialLabel = label("", 13f, accent, bold = true).apply {
            setPadding(0, dp(8), 0, dp(10))
        }
        fun refreshSpatialLabel() {
            spatialLabel.text =
                if (store.autoEq) "${str.spatial} — ${str.spatialHint}"
                else "${str.spatial} — ${str.spatialNeedsAuto}"
        }
        val autoSwitch = Switch(this).apply {
            isChecked = store.autoEq
            contentDescription = str.autoEq
            minimumHeight = dp(48)
            minWidth = dp(56)
            // Thumb/track contrast: checked accent on (64,48,124)
            // is 4.0:1 (was 2.8:1); unchecked light thumb on the
            // lightened track stays clearly visible.
            thumbTintList = ColorStateList(
                arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(accent, textMain),
            )
            trackTintList = ColorStateList(
                arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(Color.rgb(64, 48, 124), Color.rgb(104, 108, 140)),
            )
            setOnCheckedChangeListener { _, checked ->
                store.autoEq = checked
                service?.applyFx()
                refreshSpatialLabel()
                refreshEffectiveLabel()
            }
        }
        autoRow.addView(autoSwitch)
        autoCard.addView(autoRow)
        refreshSpatialLabel()
        autoCard.addView(spatialLabel)
        autoCard.addView(label(str.autoFxHint, 12f, textDim).apply {
            setLineSpacing(0f, 1.3f)
            setPadding(0, 0, 0, dp(10))
        })
        // Visible effective values: manual base + automatic additions
        // (the same FxMath the service applies), refreshed on every
        // switch, strength or slider change below.
        effectiveLabel = label("", 13f, accent, bold = true).apply {
            setLineSpacing(0f, 1.35f)
            setPadding(0, 0, 0, dp(10))
        }
        autoCard.addView(effectiveLabel)
        refreshEffectiveLabel()
        val strengthRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        listOf("gentle" to str.gentle, "balanced" to str.balanced, "strong" to str.strong)
            .forEach { (key, text) ->
                val b = pillButton(text, filled = store.autoStrength == key)
                b.minimumHeight = dp(48)
                b.isSelected = store.autoStrength == key
                b.a11yState(if (store.autoStrength == key) str.selectedState else null)
                b.setOnClickListener {
                    store.autoStrength = key
                    service?.applyFx()
                    refreshEffectiveLabel()
                    strengthRow.children().forEach { (it as? Button)?.let { btn ->
                        btn.background = focusableRounded(card, 20)
                        btn.setTextColor(textMain)
                        btn.isSelected = false
                        btn.a11yState(null)
                    } }
                    b.background = focusableRounded(accent, 20)
                    b.setTextColor(Color.BLACK)
                    b.isSelected = true
                    b.a11yState(str.selectedState)
                }
                strengthRow.addView(b, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginEnd = dp(6)
                })
            }
        autoCard.addView(strengthRow)

        // Sliders + their reset progress, so Reset updates this
        // dialog in place instead of dismissing and reopening it
        // (which lost the scroll position and flashed).
        val resetSliders = mutableListOf<Pair<SeekBar, Int>>()
        fun progressFor(value: Float, min: Float, max: Float): Int =
            LibraryLogic.sliderProgress(value, min, max)

        // --- Equalizer card ---
        val eqCard = fxCard(content, str.equalizer)
        val eq = store.eqDb
        val bandNames = listOf("60", "250", "1k", "4k", "12k")
        bandNames.forEachIndexed { i, name ->
            val slider = fxSlider(
                eqCard, name, eq[i], -12f, 12f,
                { v -> "%+.1f dB".format(Locale.ROOT, v) },
                a11yTitle = "${str.equalizer} $name Hz",
            ) { v ->
                // Mutate the local copy: re-reading store.eqDb here
                // re-parsed JSON on every slider movement event.
                eq[i] = v
                store.eqDb = eq
                scheduleApplyFx()
                refreshEffectiveLabel()
            }
            resetSliders.add(slider to progressFor(0f, -12f, 12f))
        }

        // --- Effects card: Bass / Width / Reverb ---
        val fxCardView = fxCard(content, str.effects)
        resetSliders.add(
            fxSlider(fxCardView, str.bass, store.bassDb, -12f, 12f, { v -> "%+.1f dB".format(Locale.ROOT, v) }) { v ->
                store.bassDb = v
                scheduleApplyFx()
                refreshEffectiveLabel()
            } to progressFor(0f, -12f, 12f),
        )
        resetSliders.add(
            fxSlider(fxCardView, str.width, store.widthPercent, 100f, 200f, { v -> "${kotlin.math.round(v).toInt()}%" }) { v ->
                store.widthPercent = v
                scheduleApplyFx()
                refreshEffectiveLabel()
            } to progressFor(100f, 100f, 200f),
        )
        fxCardView.addView(label(str.widthHint, 12f, textDim).apply {
            setPadding(0, 0, 0, dp(6))
        })
        resetSliders.add(
            fxSlider(fxCardView, str.reverb, store.reverbPercent, 0f, 60f, { v -> "${kotlin.math.round(v).toInt()}%" }) { v ->
                store.reverbPercent = v
                scheduleApplyFx()
                refreshEffectiveLabel()
            } to progressFor(0f, 0f, 60f),
        )

        val reset = pillButton(str.resetFx).apply {
            minimumHeight = dp(48)
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }
        content.addView(reset)
        val dialog = AlertDialog.Builder(this)
            .setTitle(str.soundStudio)
            .setView(ScrollView(this).apply {
                isFillViewport = true
                addView(content)
            })
            // Changes apply live as sliders move; the button only
            // closes, so it must not claim to "Save".
            .setPositiveButton(str.close, null)
            .create()
        dialog.setOnShowListener {
            // Title/buttons follow the app language direction too, not
            // only the content, and the window matches the app theme.
            dialog.window?.decorView?.layoutDirection =
                if (str.fa) View.LAYOUT_DIRECTION_RTL else View.LAYOUT_DIRECTION_LTR
            dialog.window?.setBackgroundDrawable(rounded(bg, 20))
        }
        // Capture this dialog's labels: Dialog.dismiss() delivers
        // the listener asynchronously, so after a rotation rebuild
        // (buildUi dismisses, showSoundStudio recreates) the old
        // dialog's listener could land after the new labels were
        // installed and null them — the rebuilt dialog's status /
        // effective lines then never refreshed again (pass 23).
        val myEffectiveLabel = effectiveLabel
        val myFxStatusLabel = fxStatusLabel
        dialog.setOnDismissListener {
            // Drop references to the dialog's views: refreshes after
            // dismissal must not write into a detached hierarchy
            // (and the views must not be retained until next open).
            if (soundStudioDialog === dialog) soundStudioDialog = null
            if (effectiveLabel === myEffectiveLabel) effectiveLabel = null
            if (fxStatusLabel === myFxStatusLabel) fxStatusLabel = null
        }
        soundStudioDialog = dialog
        reset.setOnClickListener {
            // Pass 24: zero the sliders' shared local copy too.
            // A band already sitting at the reset progress fires
            // no onChange when reset re-sets that progress, so
            // its stale value (e.g. +0.01 dB, which truncates to
            // the centre progress) survived in `eq` and the next
            // move of any other band wrote it back to the store,
            // resurrecting a band Reset had just cleared.
            eq.fill(0f)
            store.eqDb = FloatArray(5)
            store.bassDb = 0f
            store.widthPercent = 100f
            store.reverbPercent = 0f
            // Move the sliders in place (each fires its onChange,
            // which rewrites the same reset value and refreshes the
            // labels); the dialog and its scroll position stay put.
            // Auto EQ on/off and strength are the user's mode, not
            // part of the manual FX reset.
            resetSliders.forEach { (slider, progress) -> slider.progress = progress }
            handler.removeCallbacks(applyFxRunnable)
            service?.applyFx()
            refreshEffectiveLabel()
            Toast.makeText(this, str.resetFx, Toast.LENGTH_SHORT).show()
        }
        dialog.show()
    }

    private fun LinearLayout.children(): List<View> =
        (0 until childCount).map { getChildAt(it) }

    // --------------------------------------------------------- playback
    // Coalescing state for onStateChanged (pass 3): notifyState
    // fires per FX stage attach / applyFx / route repair, and each
    // used to post a full UI refresh + list rebind onto the main
    // thread in the fragile first seconds, delaying the service's
    // pause watchdog on the same handler.
    private var stateRefreshQueued = false
    private var lastListCurrentUri: String? = null
    private var lastShuffleShown: Boolean? = null
    private var lastRepeatShown: Boolean? = null

    override fun onStateChanged() {
        // Playback running clears any pending error toast: retry
        // success must never be followed by the stale failure.
        if (service?.isPlaying == true) {
            pendingErrorToast?.let { handler.removeCallbacks(it) }
            pendingErrorToast = null
        }
        if (stateRefreshQueued) return
        stateRefreshQueued = true
        handler.post {
            stateRefreshQueued = false
            refreshNowPlaying()
            // Track change (auto-advance, notification/headset Next)
            // while Sound Studio is open: effective values are a pure
            // function of settings, but refresh them and the FX
            // status banner anyway so the dialog can never show
            // values/status from the previous track or session.
            refreshEffectiveLabel()
            refreshFxStatusLabel()
            // Refresh row highlighting in place only, and only when
            // the current track actually changed (the highlight is
            // a pure function of current URI): preparing->playing
            // and per-FX-stage state changes used to rebind every
            // visible row. Rebuilding the list (new adapter) shifts
            // rows under the user's finger and causes wrong-row taps.
            val currentUri = service?.currentTrack?.uri
            if (currentUri != lastListCurrentUri) {
                lastListCurrentUri = currentUri
                trackAdapter?.notifyDataSetChanged()
            }
            if (queueDialog?.isShowing == true) {
                queueAdapter?.notifyDataSetChanged()
                refreshQueueHeader()
            }
        }
    }

    override fun onError(message: String) {
        // Never toast over playing music. The error may be stale
        // (an earlier attempt/preload) while a retry has already
        // started the track, so display is delayed briefly and
        // re-checked at show time; onStateChanged also cancels the
        // pending toast as soon as playback is running.
        if (service?.isPlaying == true) return
        pendingErrorToast?.let { handler.removeCallbacks(it) }
        val runnable = Runnable {
            pendingErrorToast = null
            if (isDestroyed) return@Runnable
            val svc = service
            if (svc?.isPlaying == true) return@Runnable
            if (message.startsWith("unplayable:") &&
                svc?.currentTrack?.title ==
                message.removePrefix("unplayable:") &&
                (svc.isPreparing && svc.playWhenPrepared)
            ) {
                return@Runnable
            }
            val text = when {
                message == "focus" -> str.focusUnavailable
                message == "focus_delayed" -> str.focusDelayed
                message.startsWith("unplayable:") ->
                    "${str.couldNotPlay}: ${message.removePrefix("unplayable:")}"
                else -> str.unplayable
            }
            Toast.makeText(this, text, Toast.LENGTH_LONG).show()
            refreshNowPlaying()
        }
        pendingErrorToast = runnable
        handler.postDelayed(runnable, 700)
    }

    /**
     * Probe embedded art only once playback is stable. Probing the
     * same URI with MediaMetadataRetriever while MediaPlayer is
     * preparing / just started contends on OEM stacks (tap fails
     * or pauses, Play later works once art is cached) — the
     * service already deferred its probe; the UI path probing
     * immediately on tap kept that contention alive. Cached art
     * shows instantly; the disc shows meanwhile.
     */
    private fun maybeLoadCover(uri: String) {
        coverProbeRetry?.let { handler.removeCallbacks(it) }
        coverProbeRetry = null
        // Pass 21: a known art-less track is settled — load()
        // would return without a callback, and every refresh
        // re-asked for the whole track.
        if (CoverArt.isKnownNoArt(uri)) return
        val svc = service
        // Unknown service state (not yet bound) defers too: a
        // recreated activity must not probe over a starting player.
        val allowed = svc != null && TransitionLogic.coverProbeAllowed(
            svc.isPreparing, svc.isPlaying, svc.msSinceStart,
        )
        if (!allowed) {
            val retry = Runnable {
                coverProbeRetry = null
                if (!isDestroyed && coverUri == uri &&
                    CoverArt.peek(uri) == null &&
                    (service == null || service?.currentTrack?.uri == uri)
                ) {
                    maybeLoadCover(uri)
                }
            }
            coverProbeRetry = retry
            // Wake just after the 4 s probe gate opens.
            handler.postDelayed(
                retry,
                (4_100L - (svc?.msSinceStart ?: 0L)).coerceIn(400L, 4_200L),
            )
            return
        }
        CoverArt.load(this, uri) { bitmap ->
            if (coverUri == uri && ::coverView.isInitialized) {
                coverView.setArt(bitmap)
                coverView.contentDescription =
                    if (bitmap != null) str.albumArt else str.albumArtMissing
            }
        }
    }

    private fun refreshNowPlaying() {
        if (!::nowTitle.isInitialized) return
        val svc = service
        val track = svc?.currentTrack
        nowTitle.text = track?.let { str.displayTitle(it.title) } ?: str.pickSong
        nowArtist.text = when {
            // Armed but silent (call holds audio focus): a clear
            // persistent state, not plain paused + a faded toast.
            svc?.isWaitingForAudioFocus == true -> str.waitingForAudio
            svc?.isPreparing == true -> str.preparing
            track != null -> listOf(
                track.artist,
                track.album.takeIf {
                    it.isNotBlank() && !it.equals(track.artist, ignoreCase = true)
                } ?: "",
            ).filter { it.isNotBlank() }.joinToString(" · ")
            else -> str.musicStays
        }
        val waiting = svc?.isWaitingForAudioFocus == true
        // Button reads Pause while waiting (tap cancels the wait);
        // the disc only rotates while actually audible/preparing.
        val playing = svc?.isPlaying == true ||
            (svc?.isPreparing == true && svc.playWhenPrepared) || waiting
        if (::coverView.isInitialized) {
            coverView.setPlaying(playing && !waiting)
            val uri = track?.uri
            if (uri != coverUri) {
                coverUri = uri
                // This track is current now: cancel any waiting
                // probe for a skipped-away track even on a cache hit.
                if (uri != null) CoverArt.prioritize(uri)
                val cached = uri?.let { CoverArt.peek(it) }
                coverView.setArt(cached)
                coverView.contentDescription =
                    if (cached != null) str.albumArt else str.albumArtMissing
                if (uri != null && cached == null) {
                    maybeLoadCover(uri)
                }
            } else if (uri != null) {
                val cached = CoverArt.peek(uri)
                if (cached != null) {
                    // Pass 22: art can land in the cache without
                    // this view's load() callback ever firing —
                    // the service's probe won, this view's waiter
                    // was capped/superseded, or the deferred retry
                    // found it cached and stood down. The same-URI
                    // branch only re-asked when art was missing, so
                    // the disc stayed up for the whole track despite
                    // the cover sitting in cache. setArt is a no-op
                    // when the bitmap is already shown.
                    coverView.setArt(cached)
                    coverView.contentDescription = str.albumArt
                } else if (!CoverArt.isKnownNoArt(uri) &&
                    coverProbeRetry == null
                ) {
                    // Same track, art still missing and no probe/retry
                    // in flight (e.g. binding finished after the first
                    // refresh deferred it): ask again.
                    maybeLoadCover(uri)
                }
            }
        }
        playButton.setImageResource(if (playing) R.drawable.ic_pause else R.drawable.ic_play)
        playButton.contentDescription = if (playing) str.pause else str.play
        shuffleButton.contentDescription =
            "${str.shufflePlay}: ${if (svc?.shuffle == true) str.on else str.off}"
        repeatButton.contentDescription =
            "${str.repeat}: ${if (svc?.repeat == true) str.on else str.off}"
        shuffleButton.isSelected = svc?.shuffle == true
        repeatButton.isSelected = svc?.repeat == true
        // Drawable/tint allocation only when the mode flips, not
        // on every state refresh in the first seconds of playback.
        if (lastShuffleShown != (svc?.shuffle == true)) {
            lastShuffleShown = svc?.shuffle == true
            shuffleButton.background =
                focusableRounded(if (svc?.shuffle == true) accent else card, 20)
            shuffleButton.imageTintList = ColorStateList.valueOf(
                if (svc?.shuffle == true) Color.BLACK else textMain,
            )
        }
        if (lastRepeatShown != (svc?.repeat == true)) {
            lastRepeatShown = svc?.repeat == true
            repeatButton.background =
                focusableRounded(if (svc?.repeat == true) accent else card, 20)
            repeatButton.imageTintList = ColorStateList.valueOf(
                if (svc?.repeat == true) Color.BLACK else textMain,
            )
        }
        // Time/duration/seek sync here too, not only in the ticker:
        // after a rebuild (rotation, language, tab) or with a
        // restored-but-not-started track the labels otherwise sit at
        // 0:00 until the ticker's change-cache happens to fire.
        if (::seekBar.isInitialized && ::timeLabel.isInitialized) {
            val dur = if ((svc?.durationMs ?: 0) > 0) svc!!.durationMs
                else (track?.durationMs ?: 0L).coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
            val pos = svc?.displayPositionMs ?: 0
            val posText = LibraryLogic.formatTime(pos.toLong())
            val durText = LibraryLogic.formatTime(dur.toLong())
            timeLabel.text = posText
            durationLabel.text = durText
            seekBar.a11yState("$posText / $durText")
            lastTickerPosSec = pos / 1000L
            lastTickerDurSec = dur / 1000L
            if (!seeking) {
                seekBar.progress = if (dur > 0) {
                    (pos.coerceIn(0, dur).toLong() * 1000 / dur).toInt()
                } else {
                    0
                }
            }
        }
    }

    // Seek ticker: runs only while the activity is resumed (started
    // in onResume, removed in onPause) and touches views only when
    // values changed. Cadence is LifecycleLogic.tickerDelayMs:
    // 500 ms while playing, slower when the position cannot move
    // on its own (every real change already refreshes via the
    // state listener), so a resumed-but-idle activity does not
    // wake the main thread every second for a static 0:00.
    private var lastTickerPosSec = -1L
    private var lastTickerDurSec = -1L
    private val tickerRunnable = object : Runnable {
        override fun run() {
            val svc = service
            if (svc != null && ::seekBar.isInitialized) {
                // Restored track: library duration + restore position
                // until a player exists.
                val dur = if (svc.durationMs > 0) svc.durationMs
                    else (svc.currentTrack?.durationMs ?: 0L).coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
                val pos = svc.displayPositionMs
                if (!seeking && dur > 0) {
                    val progress = (pos.coerceIn(0, dur).toLong() * 1000 / dur).toInt()
                    if (seekBar.progress != progress) seekBar.progress = progress
                }
                val posSec = pos / 1000L
                val durSec = dur / 1000L
                if (posSec != lastTickerPosSec) {
                    lastTickerPosSec = posSec
                    val posText = LibraryLogic.formatTime(pos.toLong())
                    timeLabel.text = posText
                    // TalkBack state text must not go stale while
                    // playing (it was only set on refreshNowPlaying).
                    seekBar.a11yState(
                        "$posText / ${LibraryLogic.formatTime(dur.toLong())}",
                    )
                }
                if (durSec != lastTickerDurSec && ::durationLabel.isInitialized) {
                    lastTickerDurSec = durSec
                    durationLabel.text = LibraryLogic.formatTime(dur.toLong())
                }
            }
            val svcNow = service
            handler.postDelayed(
                this,
                LifecycleLogic.tickerDelayMs(
                    playing = svcNow?.isPlaying == true,
                    preparingOrWaiting = svcNow?.isPreparing == true ||
                        svcNow?.isWaitingForAudioFocus == true,
                    hasTrack = svcNow?.currentTrack != null,
                ),
            )
        }
    }

    companion object {
        private const val REQ_AUDIO = 10
        private const val REQ_NOTIF = 11
        private const val REQ_PICK = 12
        private const val REQ_IMPORT = 13
        private const val REQ_EXPORT = 14
    }
}
