<script lang="ts">
  import { spellingSuggestion } from './lib/engine/searchRanker';
  import { dailySelection, localSearch, searchIndex, addListening } from './lib/discovery';
  import { constrainedNetwork } from './lib/networkQuality';
  import { readEq, writeEq } from './lib/equalizer';
  import { accountKey, accountRevision } from './lib/accountScope';
  import { drain } from './lib/cloudOutbox';
  import { onMount, tick, setContext } from 'svelte';
  import { discoverWeekly } from './lib/engine/weekly';
  import { isMac, macShortcut, swipeDetector, wheelArea } from './lib/desktopInput';
  import { createTrackLyrics } from './lib/trackLyrics.svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import AmbientBackground from './components/AmbientBackground.svelte';
  import ContextMenu from './components/ContextMenu.svelte';
  import { applyNetworkQuality } from './lib/networkQuality';
  import TrackRow from './components/TrackRow.svelte';
  import SleepTimerModal from './components/SleepTimerModal.svelte';
  import CreatePlaylistModal from './components/CreatePlaylistModal.svelte';
  import AddToPlaylistModal from './components/AddToPlaylistModal.svelte';
  import ImportPlaylistModal from './components/ImportPlaylistModal.svelte';
  import type { LibraryExportData, HandoffPayload } from './lib/deviceSync';
  import { deviceSync as deviceSyncMgr } from './lib/deviceSync';
  import HomeView from './views/HomeView.svelte';
  import SearchView from './views/SearchView.svelte';
  import PlayerBar from './components/PlayerBar.svelte';
  import AppSidebar from './components/AppSidebar.svelte';
  import MobileMiniPlayer from './components/MobileMiniPlayer.svelte';
  import MobileNav from './components/MobileNav.svelte';
  import AppHeader from './components/AppHeader.svelte';
  import CommandPalette from './components/CommandPalette.svelte';
  import Icon from './components/Icon.svelte';
  import ErrorBoundary from './components/ErrorBoundary.svelte';
  import { loadJSON, saveJSON, loadString, saveString, removeKey } from './lib/storage';
  import { transitionSeconds, openTrack, openLocalTrack, scannedTrack, indexDownloads, prefetchNextTrack, radioForTrack } from './lib/playback';
  import { queueWindow, cloudWindow, restoreSelection, offlineSlot, trackSlot, transferQueue, validQueueTrack, type QueueSnapshot } from './lib/queueCheckpoint';
  import { errorMessage, humanizeError } from './lib/errors';
  import { checkForUpdates, type UpdateInfo } from './lib/updater';
  import {
    onCloudAuthChange,
    syncCloudLibrary,
    syncLikeToCloud,
    syncPlaylistToCloud,
    deletePlaylistFromCloud,
    syncHistoryToCloud,
    syncUserStateToCloud,
    flushCloudSyncIfDirty,
    type CloudUserStatePayload
  } from './lib/cloudSync';
  import {
    broadcastPlaybackState,
    connectRealtime,
    disconnectRealtime,
    getMyDeviceInfo,
    reconnectRealtime,
    requestDeviceDiscovery,
    sendConnectCommand,
    updateConnectPresence,
    type ConnectCommand,
    type ConnectDevice,
    type ConnectStatus,
    type RemotePlaybackState
  } from './lib/rmusicConnect';
  import { shuffleFisherYates } from './utils/shuffle';
  import { requestAndroidAudioPermission, openAndroidPermissionSettings, pickFolderUniversal } from './utils/audioInfo';

  // Heavy modals, full-screen overlays & one-shot overlays are code-split:
  // memoized & preloaded for instant 1-tap open.
  const memoizeLoader = <T>(fn: () => Promise<T>) => {
    let cached: Promise<T> | null = null;
    return () => (cached ??= fn().catch(error => { cached = null; throw error; }));
  };
  const loadExploreView = memoizeLoader(() => import('./views/ExploreView.svelte'));
  const loadLibraryView = memoizeLoader(() => import('./views/LibraryView.svelte'));
  const loadDownloadsView = memoizeLoader(() => import('./views/DownloadsView.svelte'));
  const loadArtistDetailView = memoizeLoader(() => import('./views/ArtistDetailView.svelte'));
  const loadCollectionDetailView = memoizeLoader(() => import('./views/CollectionDetailView.svelte'));
  const loadSettingsModal = memoizeLoader(() => import('./components/SettingsModal.svelte'));
  const loadAudioFxModal = memoizeLoader(() => import('./components/AudioFxModal.svelte'));
  const loadConnectedDevicesModal = memoizeLoader(() => import('./components/ConnectedDevicesModal.svelte'));
  const loadListenTogetherModal = memoizeLoader(() => import('./components/ListenTogetherModal.svelte'));
  const loadDeviceSyncModal = memoizeLoader(() => import('./components/DeviceSyncModal.svelte'));
  const loadListeningStatsModal = memoizeLoader(() => import('./components/ListeningStatsModal.svelte'));
  const loadCloudAccountModal = memoizeLoader(() => import('./components/CloudAccountModal.svelte'));
  const loadZenPlayerView = memoizeLoader(() => import('./components/ZenPlayerView.svelte'));
  const loadOnboardingModal = memoizeLoader(() => import('./components/OnboardingModal.svelte'));
  const loadRightDrawer = memoizeLoader(() => import('./components/RightDrawer.svelte'));
  const loadMobileNowPlayingSheet = memoizeLoader(() => import('./components/MobileNowPlayingSheet.svelte'));
  const loadMobileBottomSheet = memoizeLoader(() => import('./components/MobileBottomSheet.svelte'));
  import { library, type LocalPlaylist, type AppSettings as LegacySettings } from './library';
  import {
    tasteProfile,
    smartSpotifyShuffle,
    homeCurator,
    smartQueueManager,
    searchRanker,
    type DailyMix
  } from './lib/engine/recommendationEngine';
  import type {
    TrackInfo,
    ArtistInfo,
    AlbumInfo,
    PlaylistInfo,
    ResolvedStream,
    PlayerStateUpdate,
    SearchAllResult,
    HomeFeedData,
    HomeShelf,
    ArtistDetail,
    CollectionDetail,
    DownloadedTrackInfo,
    SystemHealthInfo,
    YtAccountSyncResult,
    AppSettings,
    CustomPlaylist,
    DownloadProgress,
    DownloadStats,
    OfflineTrackInfo,
    ScannedAudioTrack
  } from './types';

  // Navigation: 'home' | 'explore' | 'search' | 'library' | 'settings' | 'artist' | 'collection' | 'downloads'
  type NavHistoryEntry = {
    nav: string;
    id?: string;
    scrollTop?: number;
    librarySubTab?: typeof librarySubTab;
  };
  let activeNav = $state<'home' | 'explore' | 'search' | 'library' | 'settings' | 'artist' | 'collection' | 'downloads'>('home');
  let librarySubTab = $state<'all' | 'playlists' | 'songs' | 'albums' | 'artists' | 'downloads' | 'local_music'>('all');
  let navHistory = $state<NavHistoryEntry[]>([]);
  let navForwardHistory = $state<NavHistoryEntry[]>([]);
  let savedLibraryRootScroll = 0;
  let lastMainScrollTop = 0;

  function restoreMainScroll(top: number = 0) {
    const target = Math.max(0, top || 0);
    isMainScrolled = target > 16;
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        if (mainScrollEl) {
          mainScrollEl.scrollTop = target;
          isMainScrolled = target > 16;
        }
      });
    });
  }
  let currentDetailId = $state<string | null>(null);
  let activeMood = $state<string | null>(null);
  let moodRequest = 0;
  let loadingMood = $state<string | null>(null);
  let isMainScrolled = $state(false);
  let showCommandPalette = $state(false);
  let showShortcutsModal = $state(false);

  const browseCategories = [
    { title: 'Pop Hits', color: 'bg-panel', query: 'Top Pop' },
    { title: 'Hip-Hop', color: 'bg-panel', query: 'Top Hip-Hop' },
    { title: 'Rock & Indie', color: 'bg-panel', query: 'Rock Hits' },
    { title: 'Anime & Gaming', color: 'bg-panel', query: 'Anime OST' },
    { title: 'Lo-Fi Chill', color: 'bg-panel', query: 'Lofi Chill Beats' },
    { title: 'Indonesian Pop', color: 'bg-panel', query: 'Pop Indonesia' },
    { title: 'K-Pop', color: 'bg-panel', query: 'K-Pop Top Hits' },
    { title: 'J-Pop & City Pop', color: 'bg-panel', query: 'J-Pop Top Hits' },
    { title: 'Acoustic & Ballad', color: 'bg-panel', query: 'Acoustic Hits' },
    { title: 'Electronic / Dance', color: 'bg-panel', query: 'EDM Hits' },
  ];

  // Panes & Overlays
  let showLyricsPanel = $state(false); // Right Drawer open state
  let rightDrawerTab = $state<'now_playing' | 'lyrics' | 'queue' | 'history'>('now_playing');

  function toggleNowPlayingDrawer() {
    if (showLyricsPanel && rightDrawerTab === 'now_playing') {
      showLyricsPanel = false;
    } else {
      showLyricsPanel = true;
      rightDrawerTab = 'now_playing';
    }
  }

  function toggleLyricsDrawer() {
    if (showLyricsPanel && rightDrawerTab === 'lyrics') {
      showLyricsPanel = false;
    } else {
      showLyricsPanel = true;
      rightDrawerTab = 'lyrics';
    }
  }

  function toggleQueueDrawer() {
    if (showLyricsPanel && rightDrawerTab === 'queue') {
      showLyricsPanel = false;
    } else {
      showLyricsPanel = true;
      rightDrawerTab = 'queue';
    }
  }
  let isCompactViewport = $state(typeof window !== 'undefined' ? window.innerWidth < 768 : false);
  let isMobile = $state(typeof window !== 'undefined' ? (window.innerWidth < 768 || /android|iphone|ipad|mobile/i.test(navigator.userAgent)) : false);
  let mainScrollEl = $state<HTMLElement | null>(null);
  let isMiniPiP = $state(false);
  let isScrubbing = $state(false);
  let savedWindowSize = { width: 1100, height: 720 };

  async function toggleMiniPiP() {
    try {
      const { getCurrentWindow, LogicalSize } = await import('@tauri-apps/api/window');
      const win = getCurrentWindow();
      if (!isMiniPiP) {
        savedWindowSize = {
          width: Math.max(900, window.innerWidth),
          height: Math.max(600, window.innerHeight)
        };
        isMiniPiP = true;
        isMobile = false;
        isCompactViewport = false;
        await win.setAlwaysOnTop(true).catch(() => {});
        await win.setSize(new LogicalSize(360, 150)).catch(() => {});
      } else {
        isMiniPiP = false;
        await win.setAlwaysOnTop(false).catch(() => {});
        await win.setSize(new LogicalSize(savedWindowSize.width, savedWindowSize.height)).catch(() => {});
        isCompactViewport = window.innerWidth < 768;
        isMobile = isCompactViewport || /android|iphone|ipad|mobile/i.test(navigator.userAgent);
      }
    } catch {
      isMiniPiP = !isMiniPiP;
    }
  }

  let showMobileNowPlaying = $state(false); // Full-screen Now Playing Immersion Sheet
  function backFromMobilePlayer() {
    if (mobilePlayerSubMode !== 'artwork') mobilePlayerSubMode = 'artwork';
    else showMobileNowPlaying = false;
  }
  let mobileActionTrack = $state<TrackInfo | null>(null); // Track Action Bottom Sheet
  let showCreatePlaylistModal = $state(false);
  let showImportYtModal = $state(false);
  let showYtAccountModal = $state(false);
  let isYtLoggedIn = $state(false);
  let ytAccountInfo = $state<{ name?: string | null; email?: string | null; avatar?: string | null }>({});
  let showAddToPlaylistModal = $state(false);
  let showSettingsModal = $state(false);
  let settingsSubPage = $state<string | null>(null);
  let showStatsModal = $state(false);
  let showListenTogetherModal = $state(false);
  let listenTogetherActivated = $state(false);
  let showDeviceSyncModal = $state(false);
  let showOnboarding = $state(false);
  // Handoff: pending "continue on this device?" prompt from another device.
  let handoffPrompt = $state<HandoffPayload | null>(null);
  let handoffTimeout: any = null;
  // Auto-update: pending update found by the startup check (see lib/updater.ts).
  let updateInfo = $state<UpdateInfo | null>(null);
  let updateBusy = $state(false);
  let checkingUpdate = $state(false);
  let updateStatus = $state('');

  async function applyUpdate() {
    if (!updateInfo || updateBusy) return;
    updateBusy = true;
    updateStatus = '';
    try {
      await updateInfo.apply();
    } catch {
      updateStatus = updateInfo.installed?.()
        ? 'Pembaruan terpasang. Buka ulang RMusic.'
        : 'Pembaruan gagal. Coba lagi.';
      showToast(updateStatus);
    } finally {
      updateBusy = false;
    }
  }

  async function refreshUpdate(manual: boolean) {
    if (checkingUpdate || updateInfo) return;
    checkingUpdate = true;
    updateStatus = '';
    try {
      updateInfo = await checkForUpdates(manual);
      if (manual) {
        updateStatus = updateInfo ? 'Update v' + updateInfo.version + ' tersedia' : 'Sudah versi terbaru';
        showToast(updateStatus);
      } else if (updateInfo?.signed) {
        await applyUpdate();
      }
    } catch {
      if (manual) {
        updateStatus = 'Gagal cek update';
        showToast(updateStatus);
      }
    } finally {
      checkingUpdate = false;
    }
  }

  $effect(() => {
    if (showListenTogetherModal) listenTogetherActivated = true;
  });
  let scannedLocalTracks = $state<ScannedAudioTrack[]>([]);
  let isScanningLocal = $state(false);
  let customScanFolder = $state<string | null>(null);
  let audioPermDenied = $state(false);
  let showAudioFxModal = $state(false);
  let isDspActive = $state(false);
  let showConnectedDevicesModal = $state(false);
  let offlineModeOnly = $state(false);
  let isOnline = $state(typeof navigator === 'undefined' ? true : navigator.onLine);
  let activePlaylistContext = $state<string | null>(null);
  let recentSearches = $state<string[]>(['Wuthering Waves', 'Yoasobi', 'Top Hits Indonesia', 'Anime OST']);
  const RECENT_SEARCHES_KEY = 'rmusic_recent_searches';

  // Mobile virtual keyboard & player submode states
  let isKeyboardOpen = $state(false);
  let mobilePlayerSubMode = $state<'artwork' | 'lyrics' | 'queue'>('artwork');

  $effect(() => {
    if (typeof window === 'undefined') return;

    let focusTimer: any;
    let resizeTimer: any;

    function handleFocusIn(e: FocusEvent) {
      const target = e.target as HTMLElement;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) {
        clearTimeout(focusTimer);
        focusTimer = setTimeout(() => { isKeyboardOpen = true; }, 10);
      }
    }

    function handleFocusOut() {
      clearTimeout(focusTimer);
      focusTimer = setTimeout(() => {
        const active = document.activeElement;
        if (!active || (active.tagName !== 'INPUT' && active.tagName !== 'TEXTAREA')) {
          isKeyboardOpen = false;
        }
      }, 60);
    }

    window.addEventListener('focusin', handleFocusIn);
    window.addEventListener('focusout', handleFocusOut);

    const vv = window.visualViewport;
    function handleViewportResize() {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        if (vv && window.innerHeight - vv.height > 150) {
          isKeyboardOpen = true;
        } else {
          isKeyboardOpen = false;
        }
      }, 10);
    }
    vv?.addEventListener('resize', handleViewportResize);

    return () => {
      clearTimeout(focusTimer);
      clearTimeout(resizeTimer);
      window.removeEventListener('focusin', handleFocusIn);
      window.removeEventListener('focusout', handleFocusOut);
      vv?.removeEventListener('resize', handleViewportResize);
    };
  });

  function recordRecentSearch(term: string) {
    if (!term.trim()) return;
    const filtered = recentSearches.filter(s => s.toLowerCase() !== term.toLowerCase());
    recentSearches = [term.trim(), ...filtered].slice(0, 8);
    saveJSON(accountKey(RECENT_SEARCHES_KEY), recentSearches);
  }
  function clearRecentSearches() {
    recentSearches = [];
    removeKey(accountKey(RECENT_SEARCHES_KEY));
  }
  function removeRecentSearch(term: string) {
    recentSearches = recentSearches.filter(s => s !== term);
    saveJSON(accountKey(RECENT_SEARCHES_KEY), recentSearches);
  }
  let createPlaylistInput = $state('');
  let ytImportUrl = $state('');
  let modalNewPlaylistName = $state('');
  let selectedTrackForModal = $state<TrackInfo | null>(null);

  // App Settings
  const savedInitRegion = loadString('rmusic_saved_region') || 'ID';
  let appSettings = $state<AppSettings>({
    music_region: savedInitRegion,
    streaming_quality: 'high',
    download_quality: 'high',
    mobile_streaming_quality: 'medium',
    high_performance_mode: false,
    prefetch_next: true,
    prefetch_seconds: 15,
    crossfade_seconds: 0,
    audio_normalization: false,
    dynamic_theme: true,
    accent_preset: 'crimson',
    ambient_mesh_mode: 'fluid',
    sidebar_default_expanded: true,
    lyrics_font_size: 'medium',
    lyrics_blur_inactive: true,
    max_cache_mb: 1024,
    custom_download_dir: null,
    close_to_tray: false,
    global_media_keys: true,
    ui_scale: 100
  });

  // High Performance Mode strips UI animation cost on weak devices.
  $effect(() => {
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)');
    const manual = appSettings.high_performance_mode;
    const lowMemory = ((navigator as Navigator & { deviceMemory?: number }).deviceMemory ?? 8) <= 2;
    const update = () => document.documentElement.classList.toggle('hp-mode', manual || reduce.matches || lowMemory);
    update();
    reduce.addEventListener('change', update);
    return () => reduce.removeEventListener('change', update);
  });

  let settings = $state<LegacySettings>(library.getSettings());

  // Search & Discovery State
  let searchQuery = $state('');
  let searchDebounceTimer: any = null;
  let searchRequestId = 0;
  let suggestionRequestId = 0;
  let searchFilter = $state<'all' | 'songs' | 'albums' | 'artists' | 'playlists'>('all');
  let suggestions = $state<string[]>([]);
  let isSearching = $state(false);
  let searchResult = $state<SearchAllResult>({ tracks: [], albums: [], artists: [], playlists: [] });
  // Instant Offline / Stale-While-Revalidate Home Feed Cache (Segmented by Region)
  const CACHE_HOME_KEY = 'rmusic_home_feed_cache_v5_';
  function isPureMusicTrack(t: TrackInfo | null | undefined): boolean {
    if (!t || !t.id) return false;
    const d = Number(t.duration_secs || 0);
    if (d > 0 && (d < 40 || d > 900)) return false;
    const lower = (t.title || '').toLowerCase();
    if (/hours?\s+of|1\s*hour|2\s*hour|3\s*hour|10\s*hour|full\s+album|compilation|deep\s+work|background\s+music|sleep\s+music|white\s+noise|rain\s+sounds|increase\s+brain|kumpulan\s+lagu|lagu\s+terbaru\s+viral/i.test(lower)) {
      return false;
    }
    return true;
  }
  function sanitizeTrackList(list: TrackInfo[]): TrackInfo[] {
    return Array.isArray(list) ? list.filter(isPureMusicTrack) : [];
  }
  function getCachedFeed(category: string, region: string = 'ID'): HomeFeedData | null {
    const parsed = loadJSON<HomeFeedData>(accountKey(`${CACHE_HOME_KEY}${region}_${category}`));
    if (parsed && Array.isArray(parsed.shelves) && parsed.shelves.length > 0) return parsed;
    return null;
  }
  function saveCachedFeed(category: string, data: HomeFeedData, region: string = 'ID') {
    if (data && ((data.shelves && data.shelves.length > 0) || (data.tracks && data.tracks.length > 0))) {
      saveJSON(accountKey(`${CACHE_HOME_KEY}${region}_${category}`), data);
    }
  }

  const initialFeed: HomeFeedData = {
    shelves: [],
    tracks: [],
    albums: [],
    artists: [],
    playlists: []
  };
  let homeFeed = $state<HomeFeedData>(initialFeed);
  let artistDetail = $state<ArtistDetail | null>(null);
  let collectionDetail = $state<CollectionDetail | null>(null);

  // Player Runes
  let tracks = $state<TrackInfo[]>([]);
  let currentTrack = $state<TrackInfo | null>(null);
  let currentStream = $state<ResolvedStream | null>(null);
  let queueIndex = $state(-1);
  let isPlaying = $state(false);
  let isBuffering = $state(false);
  let reservePercent = $state(0);
  // Honest phase/error surfaced to the UI. player_state comes from the core's
  // PlayerPhase; frontend stops guessing "ended" from a near-duration position.
  let playerPhase = $state<'idle' | 'resolving' | 'buffering' | 'playing' | 'paused' | 'seeking' | 'recovering' | 'ended' | 'error' | 'stopped'>('idle');
  let lastPlaybackError = $state<string | null>(null);
  type ShuffleMode = 'off' | 'smart' | 'enhanced';
  let shuffleMode = $state<ShuffleMode>('off');
  let isShuffle = $derived(shuffleMode !== 'off');
  let dailyMixes = $state<DailyMix[]>([]);
  let personalizedShelves = $state<HomeShelf[]>([]);
  let topPicksCurated = $state<TrackInfo[]>([]);
  let tasteVersion = $state(0);
  let personalizationPaused = $state(false);
  const emptyMetrics = () => ({ starts: 0, skips: 0, finished: 0, stalls: 0, startupMs: 0 });
  let sessionMetrics = $state(emptyMetrics());
  let pendingFirstAudio: number | null = null;
  let heardSecs = 0;
  let stalled = false;
  let hiddenCount = $derived.by(() => { void tasteVersion; return tasteProfile.hiddenCount; });
  setContext('rmusic-play-next', playNext);

  function togglePersonalization() {
    personalizationPaused = !personalizationPaused;
    tasteProfile.paused = personalizationPaused;
    smartQueueManager.resetSession();
    tasteVersion++;
    showToast(personalizationPaused ? 'Personalisasi dijeda untuk sesi ini.' : 'Personalisasi aktif.');
  }

  function toggleRecommendation(track: TrackInfo) {
    const hide = !tasteProfile.isHidden(track.id);
    tasteProfile.setHidden(track.id, hide);
    tasteVersion++;
    showToast(hide ? 'Disembunyikan dari rekomendasi.' : 'Lagu boleh direkomendasikan lagi.');
  }

  function eligible(t: TrackInfo) { return validQueueTrack(t) && !tasteProfile.isBuried(t.id); }
  const visibleFeed = $derived.by(() => {
    void tasteVersion;
    return { ...homeFeed, tracks: (homeFeed.tracks ?? []).filter(eligible),
      shelves: (homeFeed.shelves ?? []).map(s => ({ ...s, tracks: (s.tracks ?? []).filter(eligible) })) };
  });
  const visiblePicks = $derived.by(() => { void tasteVersion; return topPicksCurated.filter(eligible); });
  const visibleMixes = $derived.by(() => {
    void tasteVersion;
    return dailyMixes.map(m => ({ ...m, tracks: m.tracks.filter(eligible) })).filter(m => m.tracks.length);
  });
  const visibleShelves = $derived.by(() => {
    void tasteVersion;
    const shelves = personalizedShelves.map(s => ({ ...s, tracks: s.tracks.filter(eligible) }));
    if (!isOnline || offlineModeOnly) return [];
    const weekly = discoverWeekly([...visiblePicks, ...visibleMixes.flatMap(m => m.tracks),
      ...shelves.flatMap(s => s.tracks), ...(homeFeed?.tracks ?? [])], [...favoriteTracks, ...realRecentlyPlayed]);
    const shelf = (id: string, title: string, subtitle: string, tracks: TrackInfo[]): HomeShelf =>
      ({ id, title, subtitle, tracks, shelf_type: 'tracks', albums: [], artists: [], playlists: [] });
    return [
      shelf('discover-weekly', 'Temuan minggu ini', 'Artis dan lagu untuk dijelajahi', weekly),
      shelf('rewind', 'Putar lagi', 'Sudah lebih dari dua minggu tidak kamu dengar', mapAffinityTracks(tasteProfile.rewind())),
      ...shelves
    ];
  });
  let repeatMode = $state<'off' | 'all' | 'one'>('off');
  let isInfinity = $state(true); // Autoplay Endless Radio (∞)
  let isLoadingRadio = $state(false);
  let errorMsg = $state<string | null>(null);
  let isLiked = $state(false);
  let lastEndedTrackId = $state<string | null>(null);
  let prefetchedTrackId = $state<string | null>(null);

  let positionSecs = $state(0);
  let durationSecs = $state(0);
  let volume = $state(0.85);
  let isMuted = $state(false);

  // Native ticks suffice for the artwork preview. Interpolate only for visible lyrics.
  let pageVisible = $state(typeof document !== 'undefined' && !document.hidden);
  let lyricOffset = $state(0);
  let lyricPos = $derived(positionSecs + lyricOffset);
  let lastTickAt = 0;

  function syncLyricPos(pos: number) {
    positionSecs = pos;
    lyricOffset = 0;
    lastTickAt = performance.now();
  }

  $effect(() => {
    const visibleLyrics = showZenPlayer || (showMobileNowPlaying && mobilePlayerSubMode === 'lyrics') ||
      (showLyricsPanel && (rightDrawerTab === 'lyrics' || rightDrawerTab === 'now_playing'));
    if (!visibleLyrics || !lyricsSynced || !lyricsLines.length || !pageVisible || !isPlaying ||
        isBuffering || isScrubbing || remoteTargetDeviceId) return;
    let raf = 0;
    const step = (now: number) => {
      const elapsed = Math.max(0, now - lastTickAt) / 1000;
      // A delayed tick or stalled stream must not advance to the next line indefinitely.
      lyricOffset = Math.min(0.15, elapsed, durationSecs > 0 ? Math.max(0, durationSecs - positionSecs) : Infinity);
      raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => {
      cancelAnimationFrame(raf);
      lyricOffset = 0;
    };
  });

  $effect(() => {
    if (!remoteTargetDeviceId || !isPlaying || isScrubbing) return;
    const timer = setInterval(() => {
      positionSecs = durationSecs > 0 ? Math.min(durationSecs, positionSecs + 0.5) : positionSecs + 0.5;
    }, 500);
    return () => clearInterval(timer);
  });

  // Track Popover Context Menu & Sleep Timer Runes
  let activeMenuTrack = $state<TrackInfo | null>(null);
  let menuPos = $state<{ x: number; y: number }>({ x: 0, y: 0 });
  let showSleepTimerModal = $state(false);
  let sleepTimerMinutes = $state<number | null>(null);
  let sleepTimerRemainingSecs = $state<number | null>(null);
  let sleepTimerInterval: any = null;
  let sleepTimerTimeout: any = null;
  let sleepGain = 1;

  // Real Downloads & Offline State
  let activeDownloads = $state<DownloadProgress[]>([]);

  const trackLyrics = createTrackLyrics(() => currentTrack, () => currentStream?.video_id);
  let lyricsLines = $derived(trackLyrics.source?.lines ?? []);
  let lyricsSynced = $derived(trackLyrics.source?.synced ?? false);
  let lyricsFooter = $derived(trackLyrics.source?.source_footer ?? '');
  let lyricsLoading = $derived(trackLyrics.loading);
  let lyrics = $derived(trackLyrics.lyrics);

  // Local Library & Offline State
  let localPlaylists = $state<LocalPlaylist[]>([]);
  let favoriteTracks = $state<TrackInfo[]>([]);
  let viewingLocalPlaylist = $state<LocalPlaylist | null>(null);
  let realRecentlyPlayed = $state<TrackInfo[]>(library.getRecentlyPlayed());
  function mapAffinityTracks(list: ReturnType<typeof tasteProfile.getOnRepeatTracks>) {
    return list.map(a => {
      const found = realRecentlyPlayed.find(t => t.id === a.videoId)
        || favoriteTracks.find(t => t.id === a.videoId);
      return {
        id: a.videoId,
        title: a.title || found?.title || 'Unknown Title',
        artist: a.artist || found?.artist || 'Unknown Artist',
        duration_secs: a.duration_secs || found?.duration_secs || 0,
        thumbnail_url: a.thumbnail_url || found?.thumbnail_url || `https://i.ytimg.com/vi/${a.videoId}/hqdefault.jpg`,
        playCount: a.playCount
      };
    });
  }

  let onRepeatShelfTracks = $derived.by(() => {
    void tasteVersion;
    const list = tasteProfile.getOnRepeatTracks(12);
    if (!list || list.length === 0) return [];
    return mapAffinityTracks(list);
  });

  let allTimeTopTracks = $derived.by(() => {
    void tasteVersion;
    return mapAffinityTracks(tasteProfile.getAllTimeTopTracks(15));
  });

  let totalLifetimePlays = $derived.by(() => {
    void tasteVersion;
    return tasteProfile.getTotalPlayCount();
  });
  let downloadedTracks = $state<DownloadedTrackInfo[]>([]);
  let downloadsCacheMb = $state<number | null>(null);
  let downloadError = $state<string | null>(null);
  let toastNotification = $state<string | null>(null);
  let showZenPlayer = $state(false);
  let playRequestId = 0;
  let playAbortController: AbortController | null = null;
  let isTogglingPlay = false;
  let toggleGeneration = 0;
  const myConnectDevice = getMyDeviceInfo();
  let connectDevices = $state<ConnectDevice[]>([]);
  let connectStatus = $state<ConnectStatus>('disconnected');
  let remoteTargetDeviceId = $state<string | null>(null);
  let lastCloudSessionSyncMs = 0;
  let activeRemoteDevice = $derived(
    remoteTargetDeviceId ? connectDevices.find(d => d.deviceId === remoteTargetDeviceId) ?? null : null
  );

  // Cloud Account & Sync State
  let visibleTrackLimit = $state(40);
  let lastSessionSaveMs = 0;

  const SESSION_STORAGE_KEY = 'rmusic_playback_session';
  const QUEUE_STORAGE_KEY = 'rmusic_queue';
  // shortcut: sessions older than this are considered stale, not "recent", and are ignored on startup.
  const CHECKPOINT_TTL_MS = 4 * 60 * 60 * 1000;

  let queueRevision: string | undefined;
  function saveQueue() {
    const key = accountKey(QUEUE_STORAGE_KEY);
    const revision = globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random()}`;
    const stored = saveJSON(key, { tracks, queueIndex, revision });
    queueRevision = stored ? revision : undefined;
    if (!stored) saveJSON(key, queueWindow(tracks, queueIndex));
  }

  function restoreQueue() {
    const data = loadJSON<QueueSnapshot>(accountKey(QUEUE_STORAGE_KEY));
    queueRevision = data?.revision;
    // Explicit playlists may contain short clips or long mixes excluded from recommendations.
    const cleanList = Array.isArray(data?.tracks) ? data.tracks.filter(validQueueTrack) : [];
    if (cleanList.length) {
      tracks = cleanList;
      const savedIdx = data?.queueIndex;
      queueIndex = typeof savedIdx === 'number' ? Math.min(Math.max(savedIdx, 0), cleanList.length - 1) : 0;
      syncRustQueue(false);
    }
  }

  function savePlaybackSession(force = false, syncCloud = true) {
    if (!currentTrack) return;
    const now = Date.now();
    if (!force && now - lastSessionSaveMs < 3000) return;
    lastSessionSaveMs = now;
    const sessionPayload = {
      currentTrack,
      ...queueWindow(tracks, queueIndex),
      positionSecs: Math.floor(positionSecs || 0),
      durationSecs: Math.floor(durationSecs || currentTrack.duration_secs || 0),
      shuffleMode,
      repeatMode,
      volume,
      ts: now
    };
    const local = { ...sessionPayload, revision: queueRevision, absoluteIndex: queueIndex };
    if (!saveJSON(accountKey(SESSION_STORAGE_KEY), local)) {
      saveJSON(accountKey(SESSION_STORAGE_KEY), { ...local, tracks: [currentTrack], queueIndex: 0 });
    }
    if (syncCloud && isYtLoggedIn && !currentTrack.id.startsWith('local_') && (force || now - lastCloudSessionSyncMs >= 30_000)) {
      lastCloudSessionSyncMs = now;
      syncUserStateToCloud({ last_session: {
        ...sessionPayload, ...cloudWindow(sessionPayload)
      } });
    }
  }

  function restorePlaybackSession() {
    const data = loadJSON<{
      currentTrack?: TrackInfo;
      absoluteIndex?: number;
      revision?: string;
      tracks?: TrackInfo[];
      queueIndex?: number;
      positionSecs?: number;
      durationSecs?: number;
      shuffleMode?: ShuffleMode;
      repeatMode?: 'off' | 'all' | 'one';
      volume?: number;
      ts?: number;
    }>(accountKey(SESSION_STORAGE_KEY));
    // Only restore recent checkpoints to avoid resuming a session that was left idle long ago.
    if (!validQueueTrack(data?.currentTrack)) return;
    if (data.ts && (Date.now() - data.ts) > CHECKPOINT_TTL_MS) return;
    currentTrack = data.currentTrack;
    const saved = loadJSON<QueueSnapshot>(accountKey(QUEUE_STORAGE_KEY));
    const restored = restoreSelection({ ...data, currentTrack: data.currentTrack }, saved, validQueueTrack);
    queueRevision = restored.revision;
    tracks = restored.tracks;
    queueIndex = restored.queueIndex;
    positionSecs = Number(data.positionSecs) || 0;
    durationSecs = Number(data.durationSecs) || data.currentTrack.duration_secs || 0;
    if (data.shuffleMode) shuffleMode = data.shuffleMode;
    if (data.repeatMode) repeatMode = data.repeatMode;
    if (typeof data.volume === 'number' && data.volume >= 0 && data.volume <= 1) {
      volume = data.volume;
    }
    isLiked = library.isLiked(data.currentTrack.id);
    // Reopening twice without pressing Play must not invalidate the checkpoint.
    syncRustQueue(false);
    // currentStream stays null → isPlaying stays false → no autoplay.
    // When user presses play, togglePlay()'s existing "!currentStream" block starts + seeks to positionSecs.
  }

  // A delayed command must not overwrite a later choice, queue edit or device switch.
  let playbackIntent = 0;
  function beginPlaybackIntent() {
    const sequence = ++playbackIntent;
    const request = playRequestId;
    const queue = queueUpdate;
    const device = remoteTargetDeviceId;
    const scope = accountRevision();
    return () => sequence === playbackIntent && request === playRequestId &&
      queue === queueUpdate && device === remoteTargetDeviceId && scope === accountRevision();
  }

  async function selectRemoteDevice(dev: ConnectDevice) {
    const previous = remoteTargetDeviceId;
    if (previous === dev.deviceId) return;
    if (isBuffering || isTogglingPlay) {
      showToast('Tunggu sampai lagu siap diputar.');
      return;
    }
    if (currentTrack) {
      const payload = transferQueue(tracks, queueIndex, currentTrack);
      if (!payload) { showToast('File lokal hanya tersedia di perangkat ini.'); return; }
      const valid = beginPlaybackIntent();
      const sent = await sendConnectCommand({
        type: 'transfer', targetDeviceId: dev.deviceId, track: currentTrack, ...payload,
        positionSecs: Math.floor(positionSecs || 0), isPlaying
      });
      if (!valid()) return;
      if (!sent) { showToast('Gagal mengirim pemutaran ke perangkat tujuan.'); return; }
      if (previous) void sendConnectCommand({ type: 'pause', targetDeviceId: previous });
      else void invoke('stop').catch(err => console.warn('Gagal menghentikan audio lokal', err));
    }
    currentStream = null;
    resumeAfterDisconnect = null;
    remoteTargetDeviceId = dev.deviceId;
    showToast('Mengontrol ' + dev.deviceName);
  }

  async function receiveTrack(track: TrackInfo, list: TrackInfo[], slot: number, seconds: number, paused: boolean) {
    if (offlineModeOnly && !downloadedTracks.some(d => d.video_id === track.id)) {
      showToast('Lagu belum diunduh di perangkat ini.');
      return;
    }
    remoteTargetDeviceId = null;
    const pending = selectTrack(slot, list, true, seconds);
    const valid = beginPlaybackIntent();
    await pending;
    if (!valid() || currentStream?.video_id !== track.id) return;
    if (paused && isPlaying) await togglePlay();
    showToast('Pemutaran di perangkat ini');
  }

  async function selectLocalDevice() {
    if (!remoteTargetDeviceId) return;
    const targetDeviceId = remoteTargetDeviceId;
    if (!currentTrack) { remoteTargetDeviceId = null; return; }
    const track = currentTrack;
    const paused = !isPlaying;
    const slot = trackSlot(tracks, queueIndex, track.id);
    if (offlineModeOnly && !downloadedTracks.some(d => d.video_id === track.id)) {
      showToast('Lagu belum diunduh di perangkat ini.');
      return;
    }
    const valid = beginPlaybackIntent();
    const sent = await sendConnectCommand({ type: 'pause', targetDeviceId });
    if (!valid()) return;
    if (!sent) { showToast('Gagal menjeda perangkat tujuan.'); return; }
    await receiveTrack(track, slot < 0 ? [track] : tracks, Math.max(0, slot), Math.floor(positionSecs || 0), paused);
  }

  let queueUpdate = Promise.resolve();
  function syncRustQueue(persist = true) {
    if (persist) {
      saveQueue();
      // Keep the resume snapshot on the same revision even while playback is paused.
      if (currentTrack && tracks[queueIndex]?.id === currentTrack.id && !isBuffering) {
        savePlaybackSession(true, false);
      }
    }
    const videoIds = tracks.map(t => t.id);
    const currentIndex = queueIndex >= 0 && videoIds[queueIndex] === currentTrack?.id ? queueIndex : null;
    queueUpdate = queueUpdate.then(() => invoke<void>('set_queue', { videoIds, currentIndex }))
      .catch(err => console.warn('Gagal memperbarui antrean', err));
  }

  let savedAlbums = $state<AlbumInfo[]>([]);
  let savedArtists = $state<ArtistInfo[]>([]);
  let isDetailView = $derived(!!viewingLocalPlaylist || activeNav === 'artist' || activeNav === 'collection');


  let userDisplayName = $state(
    (typeof localStorage !== 'undefined' && localStorage.getItem('rmusic_display_name')) || ''
  );

  function updateDisplayName(raw: string) {
    const clean = raw.trim().slice(0, 32);
    userDisplayName = clean;
    if (typeof localStorage !== 'undefined') {
      if (clean) {
        localStorage.setItem('rmusic_display_name', clean);
        localStorage.setItem('rmusic_party_username', clean);
      } else {
        localStorage.removeItem('rmusic_display_name');
      }
    }
  }

  // Dynamic greeting based on current local hour
  let greeting = $derived.by(() => {
    const hr = new Date().getHours();
    const base = hr < 12 ? 'Good morning' : hr < 18 ? 'Good afternoon' : 'Good evening';
    return userDisplayName ? `${base}, ${userDisplayName}` : base;
  });

  function showToast(msg: string) {
    toastNotification = msg;
    setTimeout(() => {
      if (toastNotification === msg) toastNotification = null;
    }, 3200);
  }

  // A delayed first response can be server latency. Only offer the shortcut
  // while this same track is still building a playable reserve.
  const reservingTrack = $derived(
    isBuffering && reservePercent > 0 && !remoteTargetDeviceId && currentStream &&
    currentStream.video_id === currentTrack?.id ? currentStream.video_id : null
  );
  $effect(() => {
    if (!reservingTrack) return;
    const hint = 'Tekan putar untuk mulai sekarang.';
    const timer = setTimeout(() => {
      if (!toastNotification) showToast(hint);
    }, 2500);
    return () => {
      clearTimeout(timer);
      if (toastNotification === hint) toastNotification = null;
    };
  });

  async function acceptHandoffPlay() {
    const p = handoffPrompt;
    handoffPrompt = null;
    if (handoffTimeout) clearTimeout(handoffTimeout);
    if (!p) return;
    if (offlineModeOnly && !downloadedTracks.some(d => d.video_id === p.video_id)) {
      showToast('Offline Mode is on — track not downloaded');
      return;
    }
    showToast(`Continuing "${p.title}" here...`);
    const t: TrackInfo = {
      id: p.video_id,
      title: p.title || 'Handoff',
      artist: '',
      artist_id: null,
      album: null,
      album_id: null,
      duration_secs: 0,
      thumbnail_url: ''
    };
    await playTrackFresh(t, p.position_secs || 0);
  }

  function refreshLibrary() {
    const data = library.get();
    localPlaylists = data.playlists || [];
    favoriteTracks = data.liked_tracks || [];
    savedAlbums = data.saved_albums || [];
    savedArtists = data.saved_artists || [];
    realRecentlyPlayed = library.getRecentlyPlayed();
    if (viewingLocalPlaylist && !viewingLocalPlaylist.id.startsWith('daily-mix')) {
      viewingLocalPlaylist = localPlaylists.find(p => p.id === viewingLocalPlaylist!.id) || null;
    }
    if (currentTrack) {
      isLiked = library.isLiked(currentTrack.id);
    }
  }

  // BitChord v1.9: after a play only Recents + like state change, so refresh
  // those with one library read instead of three full JSON parses.
  function refreshAfterPlay() {
    const { recents, liked } = library.getRecentsAndLiked(currentTrack?.id || null);
    realRecentlyPlayed = recents;
    isLiked = liked;
  }

  let downloadRequest = 0;
  let progressRevision = 0;

  async function refreshDownloads() {
    const request = ++downloadRequest;
    const progress = progressRevision;
    // Native listing already merges registered and legacy downloads, checks
    // that files exist, and attaches their covers. Raw database rows can be stale.
    const [files, active] = await Promise.allSettled([
      invoke<DownloadedTrackInfo[]>('list_downloaded_tracks'),
      invoke<DownloadProgress[]>('get_active_downloads')
    ]);
    if (request !== downloadRequest) return;
    if (active.status === 'fulfilled' && progress === progressRevision) activeDownloads = active.value;
    if (files.status === 'fulfilled') {
      downloadedTracks = indexDownloads(files.value);
      downloadError = active.status === 'rejected' ? errorMessage(active.reason, 'loading download progress') : null;
    } else {
      downloadError = errorMessage(files.reason, 'loading offline downloads');
    }
  }

  async function refreshCacheSize() {
    try {
      const health = await invoke<{ cache_size_mb: number }>('check_system_health');
      downloadsCacheMb = typeof health?.cache_size_mb === 'number' ? health.cache_size_mb : null;
    } catch {
      // Keep prior cache value if health check fails (e.g., offline).
    }
  }

  function openTrackMenu(track: TrackInfo, e?: MouseEvent | TouchEvent, playlistId?: string) {
    if (e) {
      e.stopPropagation();
      e.preventDefault();
    }
    activePlaylistContext = playlistId || null;
    if (isMobile || (typeof window !== 'undefined' && window.matchMedia('(pointer: coarse)').matches && window.innerWidth < 1024)) {
      mobileActionTrack = track;
      return;
    }
    activeMenuTrack = track;
    if (e && 'clientX' in e && (e as MouseEvent).clientX > 0 && (e as MouseEvent).clientY > 0) {
      const mouse = e as MouseEvent;
      menuPos = {
        x: Math.max(16, Math.min(mouse.clientX, window.innerWidth - 260)),
        y: Math.max(16, Math.min(mouse.clientY, window.innerHeight - 340))
      };
    } else if (e && 'currentTarget' in e && (e as MouseEvent).currentTarget) {
      const target = (e as MouseEvent).currentTarget as HTMLElement;
      const rect = target.getBoundingClientRect();
      menuPos = {
        x: Math.max(16, Math.min(rect.right - 220, window.innerWidth - 260)),
        y: Math.max(16, Math.min(rect.bottom + 6, window.innerHeight - 340))
      };
    } else {
      menuPos = {
        x: Math.max(16, window.innerWidth / 2 - 120),
        y: Math.max(16, window.innerHeight / 2 - 160)
      };
    }
  }

  function closeTrackMenu() {
    activeMenuTrack = null;
  }

  function normalizeQueueIndex(index: number, length = tracks.length): number {
    return length === 0 ? -1 : Math.min(Math.max(index, 0), length - 1);
  }

  function playNext(track: TrackInfo) {
    closeTrackMenu();
    if (!currentTrack || tracks.length === 0) {
      void selectTrack(0, [track]);
    } else {
      const curIdx = trackSlot(tracks, queueIndex, currentTrack.id);
      const insertIdx = curIdx >= 0 ? curIdx + 1 : Math.max(0, queueIndex + 1);
      tracks.splice(insertIdx, 0, track);
      tracks = [...tracks];
      prefetchedTrackId = null;
      syncRustQueue();
      showToast(`Playing next: "${track.title}"`);
    }
  }

  function addToQueue(track: TrackInfo) {
    closeTrackMenu();
    tracks = [...tracks, track];
    syncRustQueue();
    showToast(`Added to queue: "${track.title}"`);
  }

  let lastRemovedQueueItem = $state<{ track: TrackInfo; index: number } | null>(null);

  function removeQueueTrack(index: number) {
    if (index < 0 || index >= tracks.length) return;
    const removed = tracks[index];
    tracks.splice(index, 1);
    tracks = [...tracks];
    if (index < queueIndex) {
      queueIndex--;
    }
    queueIndex = normalizeQueueIndex(queueIndex);
    syncRustQueue();
    if (removed) {
      lastRemovedQueueItem = { track: removed, index };
      const undo = lastRemovedQueueItem;
      setTimeout(() => {
        if (lastRemovedQueueItem === undo) {
          lastRemovedQueueItem = null;
        }
      }, 8000);
      showToast(`Removed "${removed.title}" from queue`);
    }
  }

  function undoRemoveQueueTrack() {
    if (!lastRemovedQueueItem) return;
    const { track, index } = lastRemovedQueueItem;
    const insertAt = Math.min(index, tracks.length);
    tracks.splice(insertAt, 0, track);
    tracks = [...tracks];
    if (insertAt <= queueIndex) {
      queueIndex++;
    }
    lastRemovedQueueItem = null;
    syncRustQueue();
    showToast(`Restored "${track.title}" to queue`);
  }

  function moveQueueTrack(fromIdx: number, toIdx: number) {
    if (fromIdx < 0 || fromIdx >= tracks.length || toIdx < 0 || toIdx >= tracks.length || fromIdx === toIdx) return;
    const updated = [...tracks];
    const [moved] = updated.splice(fromIdx, 1);
    updated.splice(toIdx, 0, moved);
    tracks = updated;
    // Keep queueIndex pointing at the same logical track after reorder
    if (queueIndex === fromIdx) {
      queueIndex = toIdx;
    } else if (fromIdx < queueIndex && toIdx >= queueIndex) {
      queueIndex--;
    } else if (fromIdx > queueIndex && toIdx <= queueIndex) {
      queueIndex++;
    }
    syncRustQueue();
  }

  function clearQueue() {
    lastRemovedQueueItem = null;
    if (currentTrack) {
      tracks = [currentTrack];
      queueIndex = 0;
    } else {
      tracks = [];
      queueIndex = -1;
    }
    syncRustQueue();
  }

  async function startRadioForTrack(track: TrackInfo, e?: Event) {
    e?.stopPropagation();
    closeTrackMenu();
    showToast(`Starting Radio from "${track.title}"...`);
    if (offlineModeOnly || !isOnline || track.id.startsWith('local_')) {
      showToast('Radio memerlukan lagu online dan koneksi internet.');
      return;
    }
    const valid = beginPlaybackIntent();
    try {
      const radioTracks = await smartQueueManager.getNextMultiSeedRadio(invoke, track, [], false, () => valid() && isOnline && !offlineModeOnly);
      if (!valid() || offlineModeOnly || !isOnline) return;
      if (!radioTracks.length) {
        showToast('No new radio tracks found');
        return;
      }
      tracks = [track, ...radioTracks];
      if (currentTrack?.id === track.id && currentStream?.video_id === track.id) {
        queueIndex = 0;
        syncRustQueue();
        if (!isPlaying) await togglePlay();
      } else {
        selectTrack(0, tracks);
      }
      showToast(`Radio loaded (${tracks.length} tracks)`);
    } catch (err) {
      if (!valid()) return;
      console.error('[radio]', err);
      showToast(errorMessage(err, 'memuat radio'));
    }
  }

  async function playDownloadedTrack(dt: DownloadedTrackInfo) {
    const t: TrackInfo = {
      id: dt.video_id,
      title: dt.title,
      artist: dt.artist,
      album: dt.album || null,
      duration_secs: dt.duration_secs || 0,
      thumbnail_url: dt.cover_data_url || (!dt.video_id.startsWith('local_') ? `https://i.ytimg.com/vi/${dt.video_id}/hqdefault.jpg` : '')
    };
    await selectTrack(0, [t], true);
  }

  async function scanLocalMusicFiles(dir?: string) {
    if (isScanningLocal) return;
    isScanningLocal = true;
    const targetDir = dir !== undefined ? dir : (customScanFolder || undefined);
    try {
      const granted = await requestAndroidAudioPermission();
      if (!granted) {
        audioPermDenied = true;
        showToast('Music & Audio permission is required to scan local songs');
        return;
      }
      audioPermDenied = false;

      const merged: ScannedAudioTrack[] = [];
      const seenPaths = new Set<string>();
      const bridge = typeof window !== 'undefined' ? window.AndroidMediaBridge : null;

      if (bridge?.queryLocalAudioFiles) {
        try {
          const raw = targetDir && bridge.queryLocalAudioFilesInFolder
            ? bridge.queryLocalAudioFilesInFolder(targetDir)
            : bridge.queryLocalAudioFiles();
          if (raw) {
            const parsed = JSON.parse(raw);
            if (Array.isArray(parsed)) {
              for (const item of parsed) {
                if (item?.file_path && !seenPaths.has(item.file_path)) {
                  seenPaths.add(item.file_path);
                  merged.push(item);
                }
              }
            }
          }
        } catch (e) {
          console.warn('Android MediaStore audio query error:', e);
        }
      }

      try {
        const dirs = targetDir ? [targetDir] : undefined;
        const res = await invoke<ScannedAudioTrack[]>('scan_local_music_files', { customDirs: dirs });
        for (const item of res || []) {
          if (item?.file_path && !seenPaths.has(item.file_path)) {
            seenPaths.add(item.file_path);
            merged.push(item);
          }
        }
      } catch (e) {
        if (merged.length === 0) throw e;
      }

      scannedLocalTracks = merged;
      showToast(`Scan complete: ${scannedLocalTracks.length} local tracks found`);
    } catch (err: any) {
      showToast(errorMessage(err, 'scanning music'));
    } finally {
      isScanningLocal = false;
    }
  }

  async function handlePickScanFolder() {
    try {
      const granted = await requestAndroidAudioPermission();
      if (!granted) {
        audioPermDenied = true;
        showToast('Enable Music & Audio permission first');
        return;
      }
      audioPermDenied = false;

      const chosen = await pickFolderUniversal();
      if (chosen) {
        customScanFolder = chosen;
        await scanLocalMusicFiles(chosen);
      }
    } catch (err: any) {
      showToast(errorMessage(err, 'selecting folder'));
    }
  }

  async function playLocalTrack(track: ScannedAudioTrack) {
    await selectTrack(0, [scannedTrack(track)], true);
  }

  async function handleSyncPartyTrack(t: TrackInfo, playing: boolean, pos: number) {
    if (!currentTrack || currentTrack.id !== t.id) {
      // Route through the standard play pipeline so buffering/currentStream stay consistent.
      if (!await playTrackFresh(t, pos)) return;
      if (playing !== isPlaying) {
        invoke('toggle_play_pause').catch(() => {});
        isPlaying = playing;
      }
    } else {
      if (Math.abs(positionSecs - pos) > 2) {
        invoke('seek_to', { seconds: pos }).catch(() => {});
      }
      if (isPlaying !== playing) {
        invoke('toggle_play_pause').catch(() => {});
        isPlaying = playing;
      }
    }
  }

  function clearSleepTimer() {
    clearTimeout(sleepTimerTimeout);
    sleepTimerTimeout = null;
    clearInterval(sleepTimerInterval);
    sleepTimerMinutes = sleepTimerRemainingSecs = null;
    if (sleepGain !== 1) {
      sleepGain = 1;
      void invoke('set_volume', { volume: getNormalizedVolume(volume) }).catch(() => {});
    }
  }

  function setSleepTimer(mins: number | null) {
    clearSleepTimer();
    if (mins === -1) {
      sleepTimerMinutes = -1;
      showToast('Sleep timer: Stop after current track');
      return;
    }
    if (!mins || mins < 0 || !Number.isFinite(mins)) {
      showToast('Sleep timer turned off');
      return;
    }
    sleepTimerMinutes = mins;
    sleepTimerRemainingSecs = mins * 60;
    const deadline = Date.now() + mins * 60000;
    showToast('Sleep timer set: ' + mins + ' min');
    // Fade within the last minute. A throttled WebView can miss ticks, so use
    // the original deadline and never overwrite the user's volume slider.
    sleepTimerInterval = setInterval(() => {
      const left = Math.max(0, deadline - Date.now());
      sleepTimerRemainingSecs = Math.ceil(left / 1000);
      if (remoteTargetDeviceId || left >= 60000) return;
      sleepGain = left / Math.min(60000, mins * 60000);
      void invoke('set_volume', { volume: getNormalizedVolume(volume) }).catch(() => {});
    }, 1000);
    sleepTimerTimeout = setTimeout(async () => {
      clearInterval(sleepTimerInterval);
      const timer = sleepTimerTimeout;
      if (remoteTargetDeviceId) {
        await sendConnectCommand({ type: 'pause', targetDeviceId: remoteTargetDeviceId });
      } else if (isBuffering) {
        playRequestId++;
        playAbortController?.abort();
        resetPlaybackEnd();
      } else if (isPlaying) {
        await togglePlay();
      }
      if (timer !== sleepTimerTimeout) return;
      clearSleepTimer();
      showToast('Sleep timer ended.');
    }, mins * 60000);
  }

  let lastNonZeroVolume = 0.8;

  function inputOverlayOpen() {
    return driving || showOnboarding || showCommandPalette || showShortcutsModal ||
      showSettingsModal || showAudioFxModal || showConnectedDevicesModal || showStatsModal ||
      showListenTogetherModal || showDeviceSyncModal || showSleepTimerModal || showYtAccountModal ||
      showCreatePlaylistModal || showImportYtModal || showAddToPlaylistModal ||
      showMobileNowPlaying || !!activeMenuTrack || !!mobileActionTrack;
  }

  function navigateHistory(direction: 'back' | 'forward') {
    if (direction === 'forward') {
      if (navForwardHistory.length) goForward();
    } else if (navHistory.length || viewingLocalPlaylist || (activeNav === 'library' && librarySubTab !== 'all')) {
      goBack();
    }
  }

  const swipe = swipeDetector();
  function trackpad(e: WheelEvent) {
    if (!e.deltaX && !e.deltaY) return;
    const blocked = !e.deltaX || e.defaultPrevented || showZenPlayer || inputOverlayOpen();
    const area = blocked ? 'ignore' : wheelArea(e.target, mainScrollEl);
    const direction = swipe(e, area);
    if (!direction || document.querySelector('[data-input-overlay]')) return;
    if (area === 'player') {
      if (!currentTrack) return;
      if (direction === 'forward') void handleNext();
      else handlePrev();
    } else navigateHistory(direction);
  }

  async function focusCatalog() {
    if (activeNav !== 'search') navigateTo('search');
    await tick();
    const field = document.querySelector<HTMLInputElement>(isCompactViewport ? '[data-mobile-search]' : '[data-desktop-search]');
    field?.focus();
    field?.select();
  }

  function handleKeydown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing || document.querySelector('[data-input-overlay]')) return;
    if (e.repeat && !e.code.startsWith('Arrow')) return;
    if (driving && e.key === 'Escape') { driving = false; return; }
    const activeEl = document.activeElement as HTMLElement | null;
    const editable = (el: EventTarget | null) => el instanceof HTMLElement &&
      (el.isContentEditable || el.matches('input, textarea, select, [role="textbox"], [role="slider"]'));
    const editing = editable(e.target) || editable(activeEl);
    const palette = (isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey || e.metaKey) &&
      !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k';
    if (isMac && !inputOverlayOpen()) {
      const action = macShortcut(e, editing);
      if (action && !(showZenPlayer && ['back', 'forward', 'search'].includes(action))) {
        e.preventDefault();
        if (e.repeat && action !== 'louder' && action !== 'quieter') return;
        switch (action) {
          case 'settings': showSettingsModal = true; break;
          case 'search': void focusCatalog(); break;
          case 'back': case 'forward': navigateHistory(action); break;
          case 'previous': handlePrev(); break;
          case 'next': void handleNext(); break;
          case 'louder': setVolume(volume + 0.05); break;
          case 'quieter': setVolume(volume - 0.05); break;
        }
        return;
      }
    }
    // Leave system shortcuts and text editing to the OS and WebView.
    if (!palette && (e.metaKey || e.ctrlKey || e.altKey || (editing && e.key !== 'Escape'))) return;
    if (showZenPlayer && !inputOverlayOpen() && ['f', 'F', 'Escape', 'l', 'L'].includes(e.key)) return;

    // Let focused interactive controls (queue rows, buttons) handle their own activation.
    // Don't steal Space/Enter/arrows while a clickable element has focus, so native keyboard
    // interaction on queue rows stays predictable.
    const isInteractive = (el: HTMLElement | null) =>
      !!el && (el.tagName === 'BUTTON' || el.tagName === 'A' || el.getAttribute('role') === 'button');
    if (isInteractive(activeEl) && (e.key === 'Enter' || e.code === 'Space')) {
      return;
    }

    if (e.key === 'Escape') {
      if (editing) activeEl?.blur();
      if (!inputOverlayOpen() && activeEl?.matches('[data-desktop-search], [data-mobile-search]')) {
        e.preventDefault();
        clearTimeout(searchDebounceTimer);
        suggestionRequestId++;
        suggestions = [];
        return;
      }
      if (showZenPlayer && inputOverlayOpen()) e.preventDefault();
      if (showCommandPalette) { showCommandPalette = false; return; }
      if (showShortcutsModal) { showShortcutsModal = false; return; }
      if (activeMenuTrack) { closeTrackMenu(); return; }
      if (mobileActionTrack) { mobileActionTrack = null; return; }
      if (showSleepTimerModal) { showSleepTimerModal = false; return; }
      if (showYtAccountModal) { showYtAccountModal = false; return; }
      if (showListenTogetherModal) { showListenTogetherModal = false; return; }
      if (showDeviceSyncModal) { showDeviceSyncModal = false; return; }
      if (showCreatePlaylistModal) { showCreatePlaylistModal = false; return; }
      if (showImportYtModal) { showImportYtModal = false; return; }
      if (showAddToPlaylistModal) { showAddToPlaylistModal = false; return; }
      if (showAudioFxModal) { showAudioFxModal = false; return; }
      if (showConnectedDevicesModal) { showConnectedDevicesModal = false; return; }
      if (showStatsModal) { showStatsModal = false; return; }
      if (showSettingsModal) {
        if (settingsSubPage) {
          settingsSubPage = null;
          return;
        }
        showSettingsModal = false;
        return;
      }
      if (showMobileNowPlaying) { backFromMobilePlayer(); return; }
      if (showZenPlayer) { showZenPlayer = false; return; }
      if (showLyricsPanel) { showLyricsPanel = false; return; }
      return;
    }

    if (palette && (isMac || !isCompactViewport)) {
      if (e.repeat || (inputOverlayOpen() && !showCommandPalette && !showShortcutsModal)) return;
      e.preventDefault();
      showCommandPalette = !showCommandPalette;
      showShortcutsModal = false;
      return;
    }

    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === '?' && (isMac || !isCompactViewport) && (!inputOverlayOpen() || showShortcutsModal)) {
      e.preventDefault();
      showShortcutsModal = !showShortcutsModal;
      showCommandPalette = false;
      return;
    }

    if (inputOverlayOpen() && !driving) {
      if (showAudioFxModal && e.key.toLowerCase() === 'e') showAudioFxModal = false;
      return;
    }
    if (e.code === 'Space') {
      e.preventDefault();
      if (!e.repeat) togglePlay();
    } else if (e.code === 'ArrowLeft') {
      e.preventDefault();
      seek(Math.max(0, positionSecs - 5));
    } else if (e.code === 'ArrowRight') {
      e.preventDefault();
      seek(Math.min(durationSecs, positionSecs + 5));
    } else if (e.code === 'ArrowUp') {
      e.preventDefault();
      setVolume(volume + 0.05);
    } else if (e.code === 'ArrowDown') {
      e.preventDefault();
      setVolume(volume - 0.05);
    } else if (e.key === 'n' || e.key === 'N') {
      e.preventDefault();
      handleNext();
    } else if (e.key === 'p' || e.key === 'P') {
      e.preventDefault();
      handlePrev();
    } else if (e.key === 'm' || e.key === 'M') {
      e.preventDefault();
      if (volume > 0) {
        lastNonZeroVolume = volume;
        setVolume(0);
      } else {
        setVolume(lastNonZeroVolume || 0.8);
      }
    } else if (e.key === 'l' || e.key === 'L') {
      e.preventDefault();
      if (showLyricsPanel && rightDrawerTab === 'lyrics') {
        showLyricsPanel = false;
      } else {
        rightDrawerTab = 'lyrics';
        showLyricsPanel = true;
      }
    } else if (e.key === 'q' || e.key === 'Q') {
      e.preventDefault();
      if (showLyricsPanel && rightDrawerTab === 'queue') {
        showLyricsPanel = false;
      } else {
        rightDrawerTab = 'queue';
        showLyricsPanel = true;
      }
    } else if (e.key === 'e' || e.key === 'E') {
      e.preventDefault();
      showAudioFxModal = !showAudioFxModal;
    } else if (e.key === 'f' || e.key === 'F' || e.key === 'F11') {
      e.preventDefault();
      if (currentTrack) showZenPlayer = !showZenPlayer;
    }
  }

  function openCreatePlaylistDialog() {
    createPlaylistInput = `My Playlist #${localPlaylists.length + 1}`;
    showCreatePlaylistModal = true;
  }

  async function confirmCreatePlaylist(customName?: string) {
    const name = customName?.trim() || createPlaylistInput.trim() || `My Playlist #${localPlaylists.length + 1}`;
    const newPl = library.createPlaylist(name);
    createPlaylistInput = '';
    showCreatePlaylistModal = false;
    refreshLibrary();
    viewingLocalPlaylist = newPl;
    librarySubTab = 'all';
    navigateTo('library', undefined, true);
    showToast(`Playlist "${newPl.name}" created`);

    if (isYtLoggedIn) {
      syncPlaylistToCloud(newPl);
    }
  }

  function toggleLikeCurrent() {
    if (currentTrack) toggleLikeTrack(currentTrack);
  }

  function toggleLikeTrack(track: TrackInfo, e?: Event) {
    e?.stopPropagation();
    const wasLiked = favoriteTracks.some(t => t.id === track.id);
    const liked = !wasLiked;
    if (currentTrack?.id === track.id) isLiked = liked;
    favoriteTracks = liked
      ? [track, ...favoriteTracks.filter(t => t.id !== track.id)]
      : favoriteTracks.filter(t => t.id !== track.id);
    showToast(liked ? `"${track.title}" liked` : `"${track.title}" unliked`);

    {
      library.toggleLike(track);
      const updated = library.get();
      localPlaylists = updated.playlists || localPlaylists;
      if (viewingLocalPlaylist?.id === 'favs') {
        viewingLocalPlaylist = localPlaylists.find(p => p.id === 'favs') || viewingLocalPlaylist;
      }
      if (liked) {
        tasteProfile.recordTrackEvent(track, 'explicit_like');
        tasteVersion++;
        homeCurator.generateBecauseYouLikedShelf(
          invoke,
          [track, ...favoriteTracks.filter(t => t.id !== track.id)],
          smartQueueManager.getSessionPlayedIds(),
          appSettings.music_region || 'ID'
        ).then(shelf => {
          if (shelf) {
            personalizedShelves = [shelf, ...personalizedShelves.filter(s => !s.id.startsWith('because-liked-'))];
          }
        }).catch(() => {});
      }
      if (isYtLoggedIn) {
        syncLikeToCloud(track, liked);
      }
    }
  }

  function openAddToPlaylist(track: TrackInfo, e?: Event) {
    e?.stopPropagation();
    closeTrackMenu();
    selectedTrackForModal = track;
    modalNewPlaylistName = '';
    showAddToPlaylistModal = true;
  }

  async function addTrackToPlaylist(plId: string) {
    if (selectedTrackForModal) {
      const track = selectedTrackForModal;
      const pl = localPlaylists.find(p => p.id === plId);
      library.addToPlaylist(plId, track);
      tasteProfile.recordTrackEvent(track, 'explicit_playlist');
      showAddToPlaylistModal = false;
      refreshLibrary();
      showToast(`Added to "${pl?.name || 'Playlist'}"`);

      if (isYtLoggedIn) {
        const updatedPl = library.get().playlists.find(p => p.id === plId);
        if (updatedPl) syncPlaylistToCloud(updatedPl, 'tracks');
      }
    }
  }

  async function createAndAddTrackToPlaylist(customName?: string) {
    if (!selectedTrackForModal) return;
    const track = selectedTrackForModal;
    const name = customName?.trim() || modalNewPlaylistName.trim() || `My Playlist #${localPlaylists.length + 1}`;
    const newPl = library.createPlaylist(name);
    library.addToPlaylist(newPl.id, track);
    tasteProfile.recordTrackEvent(track, 'explicit_playlist');
    modalNewPlaylistName = '';
    showAddToPlaylistModal = false;
    refreshLibrary();
    showToast(`Added "${track.title}" to "${newPl.name}"`);

    if (isYtLoggedIn) {
      const updatedPl = library.get().playlists.find(p => p.id === newPl.id);
      if (updatedPl) syncPlaylistToCloud(updatedPl);
    }
  }

  async function triggerDownload(track: TrackInfo, e?: Event) {
    e?.stopPropagation();
    closeTrackMenu();
    if (!isOnline || offlineModeOnly) { showToast('Unduhan memerlukan koneksi online.'); return; }
    if (track.id.startsWith('local_') || downloadedTracks.some(d => d.video_id === track.id)) {
      showToast('Lagu sudah tersedia di perangkat ini.');
      return;
    }
    const downloadScope = accountRevision();
    const learnDownload = !tasteProfile.paused;
    showToast(`Downloading "${track.title}"...`);
    try {
      await invoke('download_track', {
        videoId: track.id,
        title: track.title,
        artist: track.artist,
        album: (track as any).album || null,
        durationSecs: track.duration_secs || null,
        coverUrl: track.thumbnail_url || null,
        downloadQuality: appSettings.download_quality || 'high'
      });
      if (downloadScope !== accountRevision()) return;
      if (learnDownload) tasteProfile.recordTrackEvent(track, 'explicit_download');
      await refreshDownloads();
      showToast(`Added to download queue`);
    } catch (err) {
      console.error('[download]', err);
      showToast(errorMessage(err, 'downloading track'));
    }
  }

  // Batch download for "Download all": one invoke, Rust skips already-offline tracks.
  async function downloadAllBatch(batchTracks: TrackInfo[]) {
    if (!isOnline || offlineModeOnly) { showToast('Unduhan memerlukan koneksi online.'); return; }
    const seen = new Set<string>();
    batchTracks = batchTracks.filter(t => validQueueTrack(t) && !t.id.startsWith('local_') &&
      !seen.has(t.id) && seen.add(t.id));
    if (batchTracks.length === 0) { showToast('Tidak ada lagu untuk diunduh.'); return; }
    try {
      const queued = await invoke<number>('download_queue_batch', {
        tracks: batchTracks,
        downloadQuality: appSettings.download_quality || 'high'
      });
      await refreshDownloads();
      showToast(queued > 0 ? `Downloading ${queued} track${queued > 1 ? 's' : ''}...` : 'All tracks already downloaded');
    } catch (err) {
      console.error('[download_batch]', err);
      showToast(errorMessage(err, 'downloading collection'));
    }
  }

  async function retryDownload(download: DownloadProgress) {
    if (!isOnline || offlineModeOnly) { showToast('Unduhan memerlukan koneksi online.'); return; }
    try {
      await invoke('retry_download', {
        videoId: download.video_id,
        title: download.title,
        artist: download.artist,
        album: download.album || null,
        durationSecs: download.duration_secs || null,
        coverUrl: download.cover_url || null,
        downloadQuality: appSettings.download_quality || 'high'
      });
      showToast(`Retrying "${download.title}"...`);
    } catch (err) {
      console.error('[retry-download]', err);
      showToast(errorMessage(err, 'retrying download'));
    }
  }

  async function deleteDownloadedSong(videoId: string) {
    closeTrackMenu();
    try {
      await invoke('delete_offline_track', { videoId });
      await refreshDownloads();
      showToast('Offline download removed from disk');
    } catch (err) {
      console.error('[delete-download]', err);
      showToast(errorMessage(err, 'removing download'));
    }
  }

  async function importYouTubePlaylist(inputUrl?: string) {
    const scope = accountRevision();
    const urlOrId = inputUrl?.trim() || ytImportUrl.trim();
    if (!urlOrId) return;
    showImportYtModal = false;
    ytImportUrl = '';

    // Check if it's Spotify Playlist
    if (urlOrId.includes('spotify.com') || urlOrId.includes('spotify:')) {
      showToast('Fetching Spotify playlist...');
      try {
        const spInfo = await invoke<{ id: string; title: string; cover_url?: string; tracks: Array<{ title: string; artist: string; duration_ms?: number }> }>('fetch_spotify_playlist', { urlOrId });
        if (scope !== accountRevision()) return;
        if (!spInfo || !spInfo.tracks || spInfo.tracks.length === 0) {
          showToast('No tracks found in this Spotify playlist');
          return;
        }

        showToast(`Found ${spInfo.tracks.length} tracks in "${spInfo.title}". Matching audio...`);
        const matched: TrackInfo[] = [];
        let importedCount = 0;

        // Match tracks in batches of 4
        for (let i = 0; i < spInfo.tracks.length; i += 4) {
          const chunk = spInfo.tracks.slice(i, i + 4);
          await Promise.all(chunk.map(async (st) => {
            try {
              const query = `${st.title} ${st.artist}`.trim();
              const searchRes = await invoke<TrackInfo[]>('search_tracks', { query });
              if (scope !== accountRevision()) return;
              if (searchRes && searchRes.length > 0) {
                matched.push(searchRes[0]);
                importedCount++;
              }
            } catch (err) {
              console.warn('Match failed for', st.title, err);
            }
          }));
        }

        if (scope !== accountRevision()) return;
        const newPl = library.importExternalPlaylist(spInfo.title, matched);
        refreshLibrary();
        showToast(`Imported ${importedCount}/${spInfo.tracks.length} Spotify tracks into "${spInfo.title}"`);

        if (isYtLoggedIn) {
          const updatedPl = library.get().playlists.find(p => p.id === newPl.id);
          if (updatedPl) syncPlaylistToCloud(updatedPl);
        }

        openLocalPlaylist(newPl);
      } catch (err: any) {
        console.error('[spotify-import]', err);
        showToast(errorMessage(err, 'importing Spotify playlist'));
      }
      return;
    }

    // Standard YouTube Playlist Import
    showToast('Fetching YouTube playlist...');
    try {
      let plId = urlOrId;
      if (urlOrId.includes('list=')) {
        const match = urlOrId.match(/[?&]list=([^&]+)/);
        if (match) plId = match[1];
      }
      const collection = await invoke<CollectionDetail>('get_album_or_playlist', { id: plId, collectionType: 'playlist' });
      if (collection && collection.tracks && collection.tracks.length > 0) {
        if (scope !== accountRevision()) return;
        const pl = library.importExternalPlaylist(collection.title || 'Imported YT Playlist', collection.tracks);
        syncPlaylistToCloud(pl);
        refreshLibrary();
        showToast(`Imported "${collection.title}" (${collection.tracks.length} tracks)!`);
        openLocalPlaylist(pl);
      } else {
        showToast('Could not find tracks in this playlist');
      }
    } catch (err) {
      console.error('[import]', err);
      showToast(errorMessage(err, 'mengimpor file'));
    }
  }

  let settingsWrites = Promise.resolve();
  let settingsVersion = 0;

  function refreshStreamingPolicy() {
    return applyNetworkQuality(appSettings.streaming_quality, appSettings.mobile_streaming_quality || 'medium',
      appSettings.prefetch_next && isOnline, offlineModeOnly);
  }

  function handleUpdateSettings(newSt: AppSettings, fromCloud = false) {
    settingsVersion++;
    const regionChanged = (newSt.music_region || 'ID') !== (appSettings.music_region || 'ID');
    saveString('rmusic_crossfade', String(newSt.crossfade_seconds));
    saveString('rmusic_eq_norm', String(newSt.audio_normalization));
    appSettings = newSt;
    if (isYtLoggedIn && !fromCloud) syncUserStateToCloud({ settings: newSt });
    saveString('rmusic_saved_region', newSt.music_region || 'ID');
    if (regionChanged) {
      homeCurator.clearRegionCaches();
      topPicksCurated = [];
      dailyMixes = [];
      personalizedShelves = [];
      selectHomeFilter(currentHomeFilter, true);
    }
    const snapshot = $state.snapshot(appSettings);
    settingsWrites = settingsWrites.then(async () => {
      await invoke('update_app_settings', { settings: snapshot });
      await refreshStreamingPolicy();
    }).catch(e => showToast(errorMessage(e, 'saving settings')));
    return settingsWrites;
  }

  function applyCloudSettings(data: unknown) {
    if (!data || typeof data !== 'object' || Array.isArray(data)) return;
    const merged = $state.snapshot(appSettings);
    // A download path is meaningful only on the device that chose it.
    for (const [key, value] of Object.entries(data)) {
      if (key === 'custom_download_dir' || key.startsWith('eq_')) continue;
      if (key === 'music_region' && typeof value === 'string') merged.music_region = value;
      else if (Object.hasOwn(merged, key) && typeof value === typeof merged[key as keyof AppSettings]) {
        Object.assign(merged, { [key]: value });
      }
    }
    void handleUpdateSettings(merged, true);
  }

  function handleCrossfadeChange(secs: number) {
    void handleUpdateSettings({ ...appSettings, crossfade_seconds: secs });
  }

  function handleNormalizeChange(enabled: boolean) {
    void handleUpdateSettings({ ...appSettings, audio_normalization: enabled });
  }

  function navigateTo(nav: typeof activeNav, id?: string, keepPlaylist: boolean = false) {
    if (nav === 'downloads') {
      openDownloads();
      return;
    }
    if (activeNav !== nav || currentDetailId !== (id || null)) {
      navHistory.push({
        nav: activeNav,
        id: currentDetailId || undefined,
        scrollTop: mainScrollEl?.scrollTop || lastMainScrollTop,
        librarySubTab: activeNav === 'library' ? librarySubTab : undefined
      });
      navForwardHistory = [];
    }
    activeNav = nav;
    currentDetailId = id || null;
    errorMsg = null;

    if (!keepPlaylist && nav !== 'library') {
      viewingLocalPlaylist = null;
    }

    if (nav === 'artist' && id) {
      loadArtist(id);
    } else if (nav === 'collection' && id) {
      if (!id.startsWith('mood_')) {
        loadCollection(id);
      }
    } else if (nav === 'library') {
      if (!keepPlaylist) viewingLocalPlaylist = null;
      if (librarySubTab === 'downloads') librarySubTab = 'all';
      refreshLibrary();
      refreshDownloads();
    } else if (nav === 'home' && playsSinceHomeRefresh >= 2) {
      selectHomeFilter(currentHomeFilter, true);
    }
    isMainScrolled = false;
    mainScrollEl?.scrollTo({ top: 0 });
  }

  function openLocalPlaylist(pl: LocalPlaylist) {
    if (activeNav === 'library' && !viewingLocalPlaylist && librarySubTab === 'all') {
      savedLibraryRootScroll = mainScrollEl?.scrollTop || lastMainScrollTop;
    }
    viewingLocalPlaylist = pl;
    visibleTrackLimit = 40;
    librarySubTab = 'all';
    navigateTo('library', undefined, true);
  }

  function openLikedSongs() {
    viewingLocalPlaylist = null;
    visibleTrackLimit = 40;
    librarySubTab = 'songs';
    navigateTo('library');
  }

  function openDownloads() {
    if (activeNav !== 'downloads') {
      navHistory.push({
        nav: activeNav,
        id: currentDetailId || undefined,
        scrollTop: mainScrollEl?.scrollTop || lastMainScrollTop,
        librarySubTab: activeNav === 'library' ? librarySubTab : undefined
      });
      navForwardHistory = [];
    }
    viewingLocalPlaylist = null;
    currentDetailId = null;
    librarySubTab = 'downloads';
    refreshDownloads();
    refreshCacheSize();
    activeNav = 'downloads';
    isMainScrolled = false;
    mainScrollEl?.scrollTo({ top: 0 });
  }

  function selectBrowseCategory(cat: { query?: string; name?: string }) {
    const q = cat.query || cat.name || '';
    if (q) {
      searchQuery = q;
      executeSearch(q);
    }
  }

  function goBack() {
    if (viewingLocalPlaylist) {
      viewingLocalPlaylist = null;
      restoreMainScroll(activeNav === 'library' && librarySubTab === 'all' ? savedLibraryRootScroll : 0);
      return;
    }
    if (activeNav === 'library' && librarySubTab !== 'all') {
      librarySubTab = 'all';
      restoreMainScroll(savedLibraryRootScroll);
      return;
    }
    const curScroll = mainScrollEl?.scrollTop || lastMainScrollTop;
    const curSub = activeNav === 'library' ? librarySubTab : undefined;
    const prev = navHistory.pop();
    if (prev) {
      navForwardHistory.push({
        nav: activeNav,
        id: currentDetailId || undefined,
        scrollTop: curScroll,
        librarySubTab: curSub
      });
      activeNav = prev.nav as any;
      currentDetailId = prev.id || null;
      if (activeNav === 'library' && prev.librarySubTab) {
        librarySubTab = prev.librarySubTab;
      }
      if (activeNav === 'artist' && currentDetailId) {
        loadArtist(currentDetailId);
      } else if (activeNav === 'collection' && currentDetailId) {
        if (!currentDetailId.startsWith('mood_')) {
          loadCollection(currentDetailId);
        }
      }
      restoreMainScroll(prev.scrollTop ?? 0);
    } else {
      activeNav = 'home';
      restoreMainScroll(0);
    }
  }

  function goForward() {
    const curScroll = mainScrollEl?.scrollTop || lastMainScrollTop;
    const curSub = activeNav === 'library' ? librarySubTab : undefined;
    const next = navForwardHistory.pop();
    if (next) {
      navHistory.push({
        nav: activeNav,
        id: currentDetailId || undefined,
        scrollTop: curScroll,
        librarySubTab: curSub
      });
      activeNav = next.nav as any;
      currentDetailId = next.id || null;
      if (activeNav === 'library' && next.librarySubTab) {
        librarySubTab = next.librarySubTab;
      }
      if (activeNav === 'artist' && currentDetailId) {
        loadArtist(currentDetailId);
      } else if (activeNav === 'collection' && currentDetailId) {
        if (!currentDetailId.startsWith('mood_')) {
          loadCollection(currentDetailId);
        }
      }
      restoreMainScroll(next.scrollTop ?? 0);
    }
  }

  function navigateToArtist(name: string, id?: string | null) {
    const target = id || name;
    if (target && target !== 'Unknown Artist' && target !== 'Various Artists') {
      navigateTo('artist', target);
    }
  }

  function navigateToAlbumOrTrack(track?: TrackInfo | null) {
    if (!track) return;
    if (track.album_id) {
      navigateTo('collection', track.album_id);
    } else if (track.album) {
      executeSearch(track.album);
      searchFilter = 'albums';
    } else if (track.artist_id) {
      navigateTo('artist', track.artist_id);
    } else {
      showLyricsPanel = !showLyricsPanel;
    }
  }

  async function handleOpenDownloadFolder() {
    try {
      await invoke('open_download_dir');
    } catch (e) {
      console.error('[open-folder]', e);
      showToast(errorMessage(e, 'membuka folder'));
    }
  }

  let currentHomeFilter = $state<string>('all');
  let isLoadingHome = $state(initialFeed.shelves.length === 0);

  async function playSingle(track: TrackInfo, contextTracks?: TrackInfo[]) {
    if (currentTrack?.id === track.id) {
      togglePlay();
      return;
    }
    const idx = contextTracks?.findIndex(t => t.id === track.id) ?? -1;
    if (contextTracks && idx >= 0) {
      await selectTrack(idx, contextTracks);
      return;
    }
    const started = selectTrack(0, [track]);
    const request = playRequestId;
    const originalQueue = queueUpdate;
    const valid = () => request === playRequestId && originalQueue === queueUpdate &&
      !offlineModeOnly && isOnline && !remoteTargetDeviceId && currentStream?.video_id === track.id;
    await started;
    if (!valid() || !isInfinity) return;
    if (track.id.startsWith('local_')) return;
    const radio = await radioForTrack(track, () => valid() && isInfinity && isOnline && !offlineModeOnly);
    if (!valid() || !isInfinity) return;
    const additions = radio.filter(eligible);
    if (additions.length) {
      tracks = [...tracks, ...additions];
      syncRustQueue();
    }
  }

  let playsSinceHomeRefresh = $state(0);

  let homeRequest = 0;
  async function selectHomeFilter(f: string, forceRefresh: boolean = false) {
    const scope = accountRevision();
    const request = ++homeRequest;
    const valid = () => request === homeRequest && scope === accountRevision();
    const currentReg = appSettings.music_region || 'ID';
    const isForce = forceRefresh || (currentHomeFilter === f && homeFeed.shelves.length > 0);
    currentHomeFilter = f;
    playsSinceHomeRefresh = 0;
    const cached = !isForce ? getCachedFeed(f, currentReg) : null;
    if (cached) {
      homeFeed = cached;
      isLoadingHome = false;
    } else {
      isLoadingHome = true;
      if (forceRefresh || !homeFeed.shelves.length) {
        homeFeed = { shelves: [], tracks: [], albums: [], playlists: [], artists: [] };
      }
    }

    try {
      const isJp = currentReg === 'JP';
      const topAffinityArtists = tasteProfile.getTopArtists(8).map(a => a.artistName);
      const rawRecent = Array.from(new Set([
        ...topAffinityArtists,
        ...realRecentlyPlayed.map(t => t.artist),
        ...favoriteTracks.slice(0, 10).map(t => t.artist),
        ...savedArtists.map(a => a.name)
      ])).filter(Boolean);
      // When Japan region is active, let the backend exclusively query pure Japanese artists/charts
      const recentArtists = isJp ? [] : rawRecent;

      let fresh: HomeFeedData;
      if (f === 'all') {
        fresh = await invoke<HomeFeedData>('get_home_feed', { recentArtists, region: currentReg });
      } else {
        fresh = await invoke<HomeFeedData>('get_category_feed', { category: f, recentArtists, region: currentReg });
      }
      if (!valid()) return;
      if (fresh && ((fresh.shelves && fresh.shelves.length > 0) || (fresh.tracks && fresh.tracks.length > 0))) {
        homeFeed = fresh;
        saveCachedFeed(f, fresh, currentReg);
      } else if (!cached && f !== 'all') {
        try {
          const fallbackTracks = await invoke<TrackInfo[]>('search_tracks', { query: f });
          if (!valid()) return;
          if (fallbackTracks && fallbackTracks.length > 0) {
            homeFeed = {
              shelves: [{
                id: `${f}_fallback`,
                title: 'Rekomendasi Terpopuler',
                subtitle: 'Lagu pilihan terbaik',
                shelf_type: 'tracks',
                tracks: fallbackTracks,
                albums: [],
                playlists: [],
                artists: []
              }],
              tracks: fallbackTracks,
              albums: [],
              playlists: [],
              artists: []
            };
          }
        } catch {}
      }
      if (!valid()) return;
      // Generate Spotify-grade Daily Mixes and personalized shelves matched strictly to active region
      if (f === 'for_you' || f === 'all') {
        const knownHistory = [...realRecentlyPlayed, ...favoriteTracks];
        homeCurator.generateDailyMixes(invoke, knownHistory, isForce, currentReg).then(mixes => {
          if (valid()) dailyMixes = mixes;
        }).catch(() => {});

        homeCurator.generateTopPicks(invoke, favoriteTracks, realRecentlyPlayed, isForce, currentReg).then(picks => {
          if (valid()) topPicksCurated = picks;
        }).catch(() => {});

        Promise.all([
          homeCurator.generateBecauseYouLikedShelf(invoke, favoriteTracks, smartQueueManager.getSessionPlayedIds(), currentReg).catch(() => null),
          homeCurator.generateContextualTimeShelf(invoke, recentArtists, currentReg).catch(() => null),
          homeCurator.generateBecauseYouListenedShelves(invoke, smartQueueManager.getSessionPlayedIds(), knownHistory, currentReg).catch(() => []),
          currentReg === 'JP'
            ? homeCurator.generateSeasonalAnimeShelf(invoke, isForce).catch(() => null)
            : Promise.resolve(null)
        ]).then(([likedShelf, timeShelf, becauseShelves, animeShelf]) => {
          const combined: HomeShelf[] = [];
          if (likedShelf) combined.push(likedShelf);
          if (timeShelf && !combined.some(c => c.id === timeShelf.id)) combined.push(timeShelf);
          for (const s of becauseShelves) {
            if (!combined.some(c => c.id === s.id)) combined.push(s);
          }
          if (animeShelf && !combined.some(c => c.id === animeShelf.id)) {
            combined.push(animeShelf);
          }
          if (valid()) personalizedShelves = combined;
        });
      }
    } catch (e) {
      console.error('Home feed error:', e);
    } finally {
      if (valid()) isLoadingHome = false;
    }
  }

  async function loadHomeFeed() {
    await selectHomeFilter('all');
  }

  let detailRequest = 0;
  function beginDetailRequest() {
    const request = ++detailRequest;
    const nav = activeNav;
    const id = currentDetailId;
    const account = accountRevision();
    return () => request === detailRequest && account === accountRevision() &&
      activeNav === nav && currentDetailId === id;
  }

  async function loadArtist(artistIdOrName: string) {
    const valid = beginDetailRequest();
    artistDetail = null;
    try {
      const result = await invoke<ArtistDetail>('get_artist_details', { artistIdOrName });
      if (valid()) artistDetail = result;
    } catch (e) {
      if (valid()) errorMsg = humanizeError(e, 'memuat artis').detail;
    }
  }

  async function loadCollection(id: string) {
    const valid = beginDetailRequest();
    collectionDetail = null;
    try {
      const colType = (id.startsWith('VL') || id.startsWith('PL') || id.startsWith('RD')) ? 'playlist' : 'album';
      const result = await invoke<CollectionDetail>('get_album_or_playlist', { id, collectionType: colType });
      if (valid()) collectionDetail = result;
    } catch (e) {
      if (valid()) errorMsg = humanizeError(e, 'memuat album/playlist').detail;
    }
  }

  const catalogIndex = $derived.by(() => {
    const offline = downloadedTracks.map(d => ({
      id: d.video_id, title: d.title, artist: d.artist, album: d.album,
      duration_secs: d.duration_secs || 0, thumbnail_url: d.cover_data_url || ''
    }));
    const onlyOffline = offlineModeOnly || !isOnline;
    const libraryTracks = onlyOffline ? offline :
      [...realRecentlyPlayed, ...favoriteTracks, ...offline, ...localPlaylists.flatMap(p => p.tracks),
       ...dailyMixes.flatMap(m => m.tracks), ...(homeFeed?.tracks ?? [])];
    return searchIndex(libraryTracks);
  });
  function instantTracks(q: string) {
    return localSearch(q, catalogIndex, offlineModeOnly || !isOnline);
  }

  function invalidateSearch() {
    clearTimeout(searchDebounceTimer);
    suggestionRequestId++;
    searchRequestId++;
    suggestions = [];
    isSearching = false;
    searchResult = { tracks: [], albums: [], artists: [], playlists: [] };
  }

  function handleSearchInput(event?: Event) {
    if (event) searchQuery = (event.currentTarget as HTMLInputElement).value;
    invalidateSearch();
    if (!searchQuery.trim()) return;
    const local = instantTracks(searchQuery);
    if (activeNav === 'search') searchResult.tracks = local;
    const hints = local.slice(0, 3).map(t => t.title + ' ' + t.artist);
    suggestions = hints;
    if (offlineModeOnly || !isOnline) return;
    searchDebounceTimer = setTimeout(async () => {
      const query = searchQuery;
      const seq = ++suggestionRequestId;
      try {
        const res = await invoke<string[]>('search_suggestions', { query });
        // Drop responses for queries the user already moved past.
        if (seq !== suggestionRequestId || query !== searchQuery) return;
        suggestions = [...new Set([...hints, ...res])].slice(0, 7);
      } catch {
        if (seq === suggestionRequestId) suggestions = hints;
      }
    }, 180);
  }

  async function executeSearch(queryToUse?: string) {
    const q = (queryToUse !== undefined ? queryToUse : searchQuery).trim();
    invalidateSearch();
    if (!q) {
      navigateTo('search');
      return;
    }
    recordRecentSearch(q);
    searchQuery = q;
    isSearching = true;
    errorMsg = null;
    navigateTo('search');

    const local = instantTracks(q);
    searchResult.tracks = local;
    if (offlineModeOnly || !isOnline) {
      isSearching = false;
      if (!local.length) showToast('No downloaded songs match');
      return;
    }
    const requestId = ++searchRequestId;
    const searchOwner = accountRevision();
    try {
      let rawRes = await invoke<SearchAllResult>('search_all', { query: q });
      if (requestId !== searchRequestId || searchOwner !== accountRevision()) return;
      if (!local.length && !rawRes.tracks.length && !rawRes.albums.length && !rawRes.artists.length && !rawRes.playlists.length) {
        const options = await invoke<string[]>('search_suggestions', { query: q }).catch(() => []);
        if (requestId !== searchRequestId || searchOwner !== accountRevision()) return;
        const correction = spellingSuggestion(q, options);
        if (correction) {
          rawRes = await invoke<SearchAllResult>('search_all', { query: correction });
          if (requestId === searchRequestId && rawRes.tracks.length) showToast('Showing results for ' + correction);
        }
      }
      if (requestId !== searchRequestId || searchOwner !== accountRevision()) return;
      const ranked = searchRanker.reRankSearchResults({ ...rawRes, tracks: [...rawRes.tracks, ...local] }, q);
      // Keep literal lyric matches visible even when their titles do not contain the query.
      const ids = new Set(local.map(t => t.id));
      const bestLocal = ranked.tracks.find(t => ids.has(t.id));
      if (bestLocal && ranked.tracks.indexOf(bestLocal) > 3) {
        ranked.tracks.splice(ranked.tracks.indexOf(bestLocal), 1);
        ranked.tracks.splice(3, 0, bestLocal);
      }
      searchResult = ranked;
      if (!ranked.tracks.length && !ranked.albums.length && !ranked.artists.length && !ranked.playlists.length)
        showToast('No matches found');
    } catch (e) {
      if (requestId !== searchRequestId || searchOwner !== accountRevision()) return;
      if (!local.length) errorMsg = humanizeError(e, 'mencari lagu').detail;
      else showToast('Showing local matches');
    } finally {
      if (requestId === searchRequestId) isSearching = false;
    }
  }

  async function selectTrack(index: number, trackList?: TrackInfo[], forceRestart = false, startSecs = 0) {
    const list = trackList ?? tracks;
    const selected = list[index];
    if (!validQueueTrack(selected)) return;
    const local = selected.id.startsWith('local_');
    if (local && remoteTargetDeviceId) {
      showToast('File lokal hanya tersedia di perangkat ini.');
      return;
    }
    if (!remoteTargetDeviceId && !local && offlineModeOnly && !downloadedTracks.some(d => d.video_id === selected.id)) {
      showToast('Offline Mode is enabled - only downloaded tracks can be played');
      return;
    }
    resumeAfterDisconnect = null;
    if (!forceRestart && currentTrack?.id === selected.id && index === queueIndex && list === tracks) {
      if (isBuffering) return;
      if (currentStream?.video_id === selected.id || remoteTargetDeviceId) {
        await togglePlay();
        return;
      }
    }

    if (remoteTargetDeviceId) {
      const payload = transferQueue(list, index, selected);
      if (!payload) return;
      const valid = beginPlaybackIntent();
      const sent = await sendConnectCommand({
        type: 'play_track', targetDeviceId: remoteTargetDeviceId, track: selected, ...payload
      });
      if (!valid()) return;
      if (!sent) { showToast('Perangkat tujuan tidak merespons.'); return; }
      tracks = [...list];
      queueIndex = index;
      currentTrack = selected;
      syncLyricPos(0);
      durationSecs = selected.duration_secs || 0;
      isPlaying = true;
      return;
    }

    if (trackList) {
      if (trackList !== tracks) lastRemovedQueueItem = null;
      tracks = [...trackList];
    }
    const reqId = ++playRequestId;
    playAbortController?.abort();
    const controller = new AbortController();
    playAbortController = controller;

    queueIndex = index;

    const prevTrack = !currentStream || currentTrack?.id === lastEndedTrackId ? null : currentTrack;
    const prevPos = heardSecs;
    heardSecs = 0;
    stalled = false;
    pendingFirstAudio = performance.now();
    const prevDur = durationSecs;

    // Optimistic UI & Rust stream invoke FIRST so startup has minimal JS latency
    currentTrack = selected;
    currentStream = null;
    lastEndedTrackId = null;
    prefetchedTrackId = null;
    syncLyricPos(startSecs);
    durationSecs = selected.duration_secs || 0;
    errorMsg = null;
    reservePercent = 0;
    isBuffering = true;
    isPlaying = true;
    isLiked = favoriteTracks.some(t => t.id === selected.id);

    // Start play_track directly without a competing duplicate pre_resolve_stream request.
    const streamPromise = local ? openLocalTrack(selected, startSecs) : openTrack(selected.id, controller.signal, () => {
      if (reqId === playRequestId) showToast('Mencoba memutar ulang...');
    }, startSecs, startSecs > 0 ? 0 : transitionSeconds(appSettings.crossfade_seconds, prevTrack, selected));

    // Sync full playlist order once (preserves repeat mode and keeps track positions intact).
    syncRustQueue();
    if (prevTrack && prevPos > 0) {
      if (prevDur > 0 && prevPos >= prevDur * 0.85) {
        sessionMetrics.finished++;
        tasteProfile.recordTrackEvent(prevTrack, 'completion', prevPos, prevDur);
        smartQueueManager.logTrackCompleted(prevTrack);
      } else if (prevPos < 15) {
        sessionMetrics.skips++;
        tasteProfile.recordTrackEvent(prevTrack, 'skip_fast', prevPos, prevDur);
      } else if (prevPos < 30) {
        tasteProfile.recordTrackEvent(prevTrack, 'partial', prevPos, prevDur);
      } else {
        tasteProfile.recordTrackEvent(prevTrack, 'valid_stream', prevPos, prevDur);
      }
    }
    syncNativeMediaSession(selected, true, selected.duration_secs || 0, 0);

    try {
      const stream = await streamPromise;
      if (reqId !== playRequestId) return;
      currentStream = stream;
      if (stream.duration_secs > 0) durationSecs = stream.duration_secs;
      isPlaying = true;
      syncNativeMediaSession(selected, true, durationSecs, startSecs);
      playsSinceHomeRefresh++;
      library.recordRecentlyPlayed(selected);
      realRecentlyPlayed = library.getRecentlyPlayed();
      if (isYtLoggedIn) {
        syncHistoryToCloud(selected);
      }
      savePlaybackSession(true);
    } catch (err: any) {
      if (reqId !== playRequestId) return;
      console.error('[play_track]', err);
      invoke('stop').catch(e => console.warn('Gagal membersihkan stream', e));
      const he = humanizeError(err, 'playing track');
      if (!isOnline && he.recoverable) resumeAfterDisconnect = { id: selected.id, request: reqId, at: Date.now() };
      errorMsg = he.detail;
      showToast(he.message);
      isPlaying = false;
      syncNativeMediaSession(selected, false, durationSecs, 0);
    } finally {
      if (reqId === playRequestId) {
        isBuffering = false;
      }
    }
  }

  let pendingStop: Promise<void> | null = null;
  let nativeIntent = 0;

  function pauseLoading() {
    if (remoteTargetDeviceId || !currentTrack) return;
    nativeIntent++;
    playbackIntent++;
    toggleGeneration++;
    isTogglingPlay = false;
    playRequestId++;
    playAbortController?.abort();
    resumeAfterDisconnect = null;
    currentStream = null;
    reservePercent = 0;
    isBuffering = false;
    isPlaying = false;
    playerPhase = 'paused';
    syncNativeMediaSession(currentTrack, false, durationSecs, positionSecs);
    savePlaybackSession(true);
    const stopped = invoke<void>('stop').catch(err => console.warn('Gagal menghentikan stream', err));
    pendingStop = stopped;
    void stopped.then(() => { if (pendingStop === stopped) pendingStop = null; });
  }

  async function togglePlay() {
    const intent = ++playbackIntent;
    if (pendingStop) {
      const request = playRequestId;
      await pendingStop;
      if (intent !== playbackIntent || request !== playRequestId) return;
    }
    resumeAfterDisconnect = null;
    if (remoteTargetDeviceId) {
      const valid = beginPlaybackIntent();
      const before = isPlaying;
      isPlaying = !before;
      const sent = await sendConnectCommand({ type: 'toggle_play', targetDeviceId: remoteTargetDeviceId });
      if (!sent && valid()) {
        isPlaying = before;
        showToast('Gagal mengirim perintah ke perangkat tujuan.');
      }
      return;
    }
    if (isBuffering && reservePercent && currentStream) {
      await invoke('play_now', { trackId: currentStream.video_id })
        .catch(err => console.warn('Gagal memulai pemutaran', err));
      return;
    }
    if (isBuffering) { pauseLoading(); return; }
    if (isTogglingPlay) return;
    if (!currentTrack) {
      if (tracks.length > 0) {
        await selectTrack(0);
        return;
      }
      if (homeFeed?.tracks && homeFeed.tracks.length > 0) {
        playSingle(homeFeed.tracks[0]);
        return;
      }
      if (searchResult?.tracks && searchResult.tracks.length > 0) {
        playSingle(searchResult.tracks[0]);
        return;
      }
      return;
    }

    isTogglingPlay = true;
    const toggleId = ++toggleGeneration;
    const toggledRequest = playRequestId;
    try {
      // If session was restored on startup and stream hasn't been opened yet, start and seek to saved position
      if (!currentStream) {
        if (offlineModeOnly && !currentTrack.id.startsWith('local_') &&
          !downloadedTracks.some(d => d.video_id === currentTrack?.id)) {
          showToast('Lagu belum diunduh di perangkat ini.');
          return;
        }
        const reqId = ++playRequestId;
        playAbortController?.abort();
        playAbortController = null;
        const resumePos = positionSecs > 2 && positionSecs < (durationSecs || 99999) - 2 ? positionSecs : 0;
        isBuffering = true;
        try {
          const stream = currentTrack.id.startsWith('local_')
            ? await openLocalTrack(currentTrack, resumePos)
            : await invoke<ResolvedStream>('play_track', { videoId: currentTrack.id, startSecs: resumePos });
          if (reqId !== playRequestId) return;
          currentStream = stream;
          lastEndedTrackId = null;
          if (stream.duration_secs > 0) durationSecs = stream.duration_secs;
          positionSecs = resumePos;
          isPlaying = true;
          syncNativeMediaSession(currentTrack, true, durationSecs, positionSecs);
        } catch (err: any) {
          if (reqId !== playRequestId) return;
          errorMsg = humanizeError(err, 'melanjutkan pemutaran').detail;
          currentStream = null;
          isPlaying = false;
          invoke('stop').catch(e => console.warn('Gagal membersihkan stream', e));
          syncNativeMediaSession(currentTrack, false, durationSecs, positionSecs);
        } finally {
          if (reqId === playRequestId) {
            isBuffering = false;
          }
        }
        return;
      }

      const prevPlaying = isPlaying;
      isPlaying = !isPlaying;
      try {
        const nowPlaying = await invoke<boolean>('toggle_play_pause');
        if (toggledRequest !== playRequestId) return;
        if (!prevPlaying && !nowPlaying && currentTrack) {
          currentStream = null;
        } else {
          isPlaying = nowPlaying;
          syncNativeMediaSession(currentTrack, nowPlaying, durationSecs, positionSecs);
          savePlaybackSession(true);
          return;
        }
      } catch (err) {
        if (toggledRequest !== playRequestId) return;
        isPlaying = prevPlaying;
        errorMsg = humanizeError(err, 'mengubah status pemutaran').detail;
        if (prevPlaying || !currentTrack) return;
        currentStream = null;
      }
    } finally {
      if (toggleId === toggleGeneration) isTogglingPlay = false;
    }
    // Reopen from the checkpoint when a dead sink cannot resume.
    if (currentTrack && !currentStream) await togglePlay();
  }

  let isCrossfading = false;
  let resumeAfterDisconnect: { id: string; request: number; at: number } | null = null;

  // Play a track through the standard selectTrack pipeline (buffer/currentStream/lyrics/
  // queue all stay consistent) and optionally seek into it. Party-sync and device-handoff
  // used to call play_track directly, which could leave isBuffering stuck or currentStream
  // out of sync with the tick-track guard.
  async function playTrackFresh(trackInput: TrackInfo, seekPos = 0): Promise<boolean> {
    await selectTrack(0, [trackInput], true, Math.max(0, seekPos || 0));
    return currentTrack?.id === trackInput.id && currentStream?.video_id === trackInput.id;
  }

  function getNormalizedVolume(raw: number): number {
    if (isMuted) return 0;
    return sleepGain * Math.pow(Math.max(0, Math.min(1, raw)), 2.2);
  }

  async function applyShuffleToQueue(mode: 'smart' | 'enhanced') {
    if (tracks.length <= 1) return;
    const current = currentTrack;
    const selectedSlot = current ? trackSlot(tracks, queueIndex, current.id) : -1;
    const remaining = tracks.filter((_, i) => i !== selectedSlot);
    let shuffled = smartSpotifyShuffle(remaining, smartQueueManager.getSessionPlayedIds());
    if (mode === 'enhanced' && isOnline && !offlineModeOnly && !shuffled[0]?.id.startsWith('local_')) {
      const valid = beginPlaybackIntent();
      shuffled = await smartQueueManager.applyEnhancedAiShuffle(invoke, shuffled);
      if (!valid() || shuffleMode !== mode || offlineModeOnly) return;
    }
    tracks = current ? [current, ...shuffled] : shuffled;
    queueIndex = 0;
    syncRustQueue();
  }

  async function cycleShuffleMode() {
    if (shuffleMode === 'off') {
      shuffleMode = 'smart';
      showToast('Smart Shuffle enabled');
      await applyShuffleToQueue('smart');
    } else if (shuffleMode === 'smart') {
      shuffleMode = 'enhanced';
      showToast('Enhanced AI Shuffle enabled');
      await applyShuffleToQueue('enhanced');
    } else {
      shuffleMode = 'off';
      showToast('Shuffle off');
    }
  }

  function cycleRepeat() {
    if (repeatMode === 'off') {
      repeatMode = 'all';
      invoke('set_queue_repeat', { mode: 'all' }).catch(() => {});
      showToast('Repeat All');
    } else if (repeatMode === 'all') {
      repeatMode = 'one';
      invoke('set_queue_repeat', { mode: 'one' }).catch(() => {});
      showToast('Repeat One');
    } else {
      repeatMode = 'off';
      invoke('set_queue_repeat', { mode: 'off' }).catch(() => {});
      showToast('Repeat off');
    }
  }

  let driving = $state(false);
  function makePersonalMix() {
    return dailySelection([
      ...topPicksCurated, ...dailyMixes.flatMap(m => m.tracks), ...(homeFeed?.tracks || []),
      ...realRecentlyPlayed, ...localPlaylists.flatMap(p => p.tracks)
    ].filter(eligible), favoriteTracks.filter(eligible));
  }

  function usePersonalMix(action: 'play' | 'save' | 'download') {
    const mix = makePersonalMix();
    if (!mix.length) { showToast('Listen to a few songs first'); return; }
    if (action === 'play' && offlineModeOnly) {
      const saved = new Set(downloadedTracks.map(d => d.video_id));
      const offline = mix.filter(t => saved.has(t.id));
      if (offline.length) void selectTrack(0, offline, true);
      else showToast('No tracks from this mix are offline yet');
      return;
    }
    if (action === 'download') {
      const ids = new Set([...downloadedTracks, ...activeDownloads].map(d => d.video_id));
      const picks = mix.filter(t => !ids.has(t.id)).slice(0, 5);
      if (!picks.length) { showToast('Already offline or queued'); return; }
      if (!isOnline || offlineModeOnly) { showToast('Downloads need a connection'); return; }
      if (constrainedNetwork()) { showToast('Use an unrestricted connection for Smart Download'); return; }
      void downloadAllBatch(picks);
    } else if (action === 'save') {
      const playlist = library.createPlaylist('Daily Mix · ' + new Date().toLocaleDateString(), undefined, mix);
      refreshLibrary();
      if (isYtLoggedIn) syncPlaylistToCloud(playlist);
      openLocalPlaylist(playlist);
    } else {
      void selectTrack(0, mix, true);
    }
  }

  function playDailyMix(mix: DailyMix) {
    if (!mix.tracks || mix.tracks.length === 0) return;
    void selectTrack(0, mix.tracks, true);
    showToast(`Playing ${mix.title} (${mix.tracks.length} tracks)`);
  }

  async function playMoodStation(moodKey: string, moodTitle: string, autoPlay: boolean = true) {
    if (activeMood === moodKey && collectionDetail?.id === `mood_${moodKey}`) {
      if (activeNav !== 'collection') {
        navHistory.push({ nav: activeNav, id: currentDetailId || undefined, scrollTop: mainScrollEl?.scrollTop || 0 });
        activeNav = 'collection';
        currentDetailId = `mood_${moodKey}`;
        mainScrollEl?.scrollTo({ top: 0 });
      } else if (autoPlay) {
        togglePlay();
      }
      return;
    }

    const request = ++moodRequest;
    const stillHere = beginDetailRequest();
    const stillSelected = autoPlay ? beginPlaybackIntent() : () => true;
    loadingMood = moodKey;
    showToast(autoPlay ? `Playing ${moodTitle} station...` : `Opening ${moodTitle} station...`);

    const moodQueries: Record<string, string> = {
      heartbreak: 'Olivia Rodrigo Joji NIKI sad heartbreak songs',
      energy: 'The Weeknd Dua Lipa Imagine Dragons upbeat workout songs',
      relax: 'Honne Lauv Keshi NIKI chill acoustic songs',
      feel_good: 'Bruno Mars Pharrell Justin Timberlake feel good hits',
      focus: 'Nujabes Jinsang Potsu Idealism Kudasaibeats lofi tracks',
      romance: 'Ed Sheeran Taylor Swift John Mayer romantic love songs',
      party: 'Calvin Harris David Guetta Avicii Zedd dance hits',
      melancholy: 'Billie Eilish Lana Del Rey Cigarettes After Sex slow songs',
      sleep: 'Novo Amor Olafur Arnalds Ludovico Einaudi Yiruma piano tracks'
    };

    const moodDescriptions: Record<string, string> = {
      heartbreak: 'Breakup anthems, one tear at a time.',
      energy: 'High-voltage tracks for workouts and pure motivation.',
      relax: 'Calm lo-fi, acoustic gems, and gentle melodies.',
      feel_good: 'Uplifting hits and positive energy to brighten your day.',
      focus: 'Ambient beats and instrumental tones for deep work & study.',
      romance: 'Sweet love ballads and romantic acoustic melodies.',
      party: 'Dance club anthems and irresistible upbeat rhythms.',
      melancholy: 'Atmospheric slow tracks for quiet, reflective moments.',
      sleep: 'Soft ambient waves and calming sounds for peaceful rest.'
    };

    const baseQuery = moodQueries[moodKey] || `${moodTitle} songs`;
    const query = appSettings.music_region === 'JP' ? `${baseQuery} J-Pop Japanese` : baseQuery;

    try {
      let rawResults = await invoke<TrackInfo[]>('search_tracks', { query });
      if (!stillHere() || !stillSelected()) return;
      if (rawResults && rawResults.length > 0) {
        const musicOnly = sanitizeTrackList(rawResults);
        const results = musicOnly.length >= 3 ? musicOnly : rawResults.filter(t => !t.duration_secs || t.duration_secs <= 900);
        activeMood = moodKey;

        // Open collection view showing all songs in this mood station!
        const cover = results[0]?.thumbnail_url || '';
        collectionDetail = {
          id: `mood_${moodKey}`,
          title: `${moodTitle} Station`,
          author: moodDescriptions[moodKey] || 'Curated by RMusic',
          thumbnail_url: cover,
          year: 2026,
          tracks: results
        };

        if (activeNav !== 'collection' || currentDetailId !== `mood_${moodKey}`) {
          navHistory.push({ nav: activeNav, id: currentDetailId || undefined, scrollTop: mainScrollEl?.scrollTop || 0 });
          navForwardHistory = [];
        }
        activeNav = 'collection';
        currentDetailId = `mood_${moodKey}`;
        mainScrollEl?.scrollTo({ top: 0 });

        if (autoPlay) {
          void selectTrack(0, results, true);
          showToast(`Playing ${moodTitle} station (${results.length} tracks)`);
        } else {
          showToast(`${moodTitle} station: ${results.length} tracks ready`);
        }
      } else {
        showToast(`Could not load tracks for ${moodTitle}`);
      }
    } catch (err) {
      if (!stillHere() || !stillSelected()) return;
      console.error('Failed to load mood station:', err);
      showToast(`Failed to load ${moodTitle} station`);
    } finally {
      if (request === moodRequest) loadingMood = null;
    }
  }

  function openMoodStation(moodKey: string, moodTitle: string) {
    playMoodStation(moodKey, moodTitle, false);
  }

  async function playCollection(id: string) {
    const valid = beginPlaybackIntent();
    try {
      showToast('Loading collection...');
      const colType = (id.startsWith('VL') || id.startsWith('PL') || id.startsWith('RD')) ? 'playlist' : 'album';
      const col = await invoke<CollectionDetail>('get_album_or_playlist', { id, collectionType: colType });
      if (!valid()) return;
      if (col?.tracks?.length) {
        void selectTrack(0, col.tracks, true);
        showToast(`Playing ${col.title} (${col.tracks.length} tracks)`);
      }
    } catch (e) {
      if (!valid()) return;
      console.error('[play-collection]', e);
      showToast(errorMessage(e, 'playing collection'));
    }
  }

  /// Ask the core-owned PlayQueue for the scheduled next track id (duplicate- and
  /// repeat-aware). Returns null when the queue says clean end (repeat off).
  /// Falls back to the sequential position only if the core is unreachable.
  async function coreNextIndex(): Promise<number | null> {
    const ct = currentTrack?.id;
    if (!ct) return null;
    if (offlineModeOnly || !isOnline) {
      return offlineSlot(tracks, queueIndex, 1, repeatMode === 'all', new Set(downloadedTracks.map(d => d.video_id)));
    }
    try {
      await queueUpdate;
      const videoId = await invoke<string | null>('queue_next', { currentVideoId: ct });
      if (videoId == null) return null;
      // Prefer the immediate next slot when the playlist contains duplicate track IDs.
      if (queueIndex >= 0 && queueIndex + 1 < tracks.length && tracks[queueIndex + 1]?.id === videoId) {
        return queueIndex + 1;
      }
      const idx = tracks.findIndex(t => t.id === videoId);
      return idx >= 0 ? idx : null;
    } catch {
      const nextIdx = queueIndex + 1;
      if (nextIdx < tracks.length) return nextIdx;
      return null;
    }
  }

  async function handleNext() {
    resumeAfterDisconnect = null;
    if (remoteTargetDeviceId) {
      void sendConnectCommand({ type: 'next', targetDeviceId: remoteTargetDeviceId });
      return;
    }
    if (tracks.length === 0) return;
    // The shuffled queue is already in playback order. Follow it so next,
    // prefetch and the visible queue never choose three different songs.
    const valid = beginPlaybackIntent();
    const target = await coreNextIndex();
    if (!valid()) return;
    if (target != null) {
      selectTrack(target, undefined, true);
      return;
    }
    // Core says clean end (repeat off, nothing after). If radio/infinity is on,
    // keep extending — that's frontend recommendation, not a user queue decision.
    if (isInfinity && currentTrack && !currentTrack.id.startsWith('local_') && !offlineModeOnly && isOnline) {
      try {
        const newOnes = await smartQueueManager.getNextMultiSeedRadio(invoke, currentTrack, tracks,
          !constrainedNetwork(), () => valid() && isInfinity && isOnline && !offlineModeOnly);
        if (!valid() || !isInfinity || offlineModeOnly || !isOnline) return;
        if (newOnes.length > 0) {
          void selectTrack(tracks.length, [...tracks, ...newOnes], true);
          return;
        }
      } catch {}
    }
  }

  function handlePrev() {
    resumeAfterDisconnect = null;
    if (remoteTargetDeviceId) {
      void sendConnectCommand({ type: 'prev', targetDeviceId: remoteTargetDeviceId });
      return;
    }
    if (tracks.length === 0) return;
    if (positionSecs > 3) {
      seek(0);
      return;
    }
    const id = currentTrack?.id;
    if (offlineModeOnly || !isOnline) {
      const slot = offlineSlot(tracks, queueIndex, -1, true, new Set(downloadedTracks.map(d => d.video_id)));
      if (slot !== null) void selectTrack(slot, undefined, true);
      return;
    }
    const slot = queueIndex > 0 ? queueIndex - 1 : tracks.length - 1;
    if (!id || shuffleMode !== 'off') { void selectTrack(slot, undefined, true); return; }
    const valid = beginPlaybackIntent();
    void queueUpdate.then(async () => {
      if (!valid()) return;
      const previous = await invoke<string | null>('queue_prev', { currentVideoId: id }).catch(() => null);
      if (!valid()) return;
      const match = previous ? trackSlot(tracks, slot, previous) : -1;
      void selectTrack(match < 0 ? slot : match, undefined, true);
    });
  }

  async function seek(seconds: number) {
    if (!Number.isFinite(seconds)) return;
    seconds = Math.max(0, Math.min(seconds, durationSecs > 0 ? durationSecs : 86400));
    playbackIntent++;
    const request = playRequestId;
    syncLyricPos(seconds);
    if (remoteTargetDeviceId) {
      void sendConnectCommand({ type: 'seek', targetDeviceId: remoteTargetDeviceId, seconds });
      return;
    }
    try {
      await invoke('seek_to', { seconds });
    } catch (err: any) {
      if (request === playRequestId) errorMsg = humanizeError(err, 'melompat ke posisi lagu').detail;
    }
  }

  function setVolume(val: number) {
    if (!Number.isFinite(val)) return;
    volume = Math.max(0, Math.min(1, val));
    saveString('rmusic_volume', String(volume));
    if (remoteTargetDeviceId) {
      void sendConnectCommand({ type: 'volume', targetDeviceId: remoteTargetDeviceId, volume });
      return;
    }
    invoke('set_volume', { volume: getNormalizedVolume(volume) }).catch(() => {});
  }

  async function handleVolume(e: Event) {
    const val = parseFloat((e.target as HTMLInputElement).value);
    setVolume(val);
  }

  async function handleTrackEnded() {
    const completed = durationSecs > 0 ? heardSecs >= durationSecs * 0.8 : heardSecs >= 30;
    if (currentTrack && completed) {
      sessionMetrics.finished++;
      tasteProfile.recordTrackEvent(currentTrack, 'completion', heardSecs, durationSecs);
      tasteVersion++;
      smartQueueManager.logTrackCompleted(currentTrack);
    }
    if (sleepTimerMinutes === -1) {
      sleepTimerMinutes = null;
      sleepTimerRemainingSecs = null;
      resetPlaybackEnd();
      showToast('Sleep timer finished. Track stopped.');
      return;
    }
    if (repeatMode === 'one') {
      if (currentTrack && completed) {
        tasteProfile.recordTrackEvent(currentTrack, 'loop', heardSecs, durationSecs);
        tasteVersion++;
      }
      // Reset the end-guard only after the replay actually starts: while the audio thread
      // re-appends the source it still reports this same ended track, and an immediate
      // reset would let those ticks fire handleTrackEnded again (double replay).
      const valid = beginPlaybackIntent();
      invoke('replay_current_track').then(() => {
        if (!valid()) return;
        lastEndedTrackId = null;
        heardSecs = 0;
        stalled = false;
        positionSecs = 0;
        isPlaying = true;
      }).catch(() => {
        if (!valid()) return;
        lastEndedTrackId = null;
        selectTrack(queueIndex, undefined, true);
      });
      return;
    }
    // Natural-end transition is owned by the core queue (duplicate-aware,
    // repeat-aware). Core already wrapped repeat-all; it returns None only when
    // the queue truly ends (repeat off).
    const valid = beginPlaybackIntent();
    const target = await coreNextIndex();
    if (!valid()) return;
    if (target != null) {
      selectTrack(target, undefined, true);
      return;
    }
    // Queue is exhausted and repeat is off. Extend via radio only when the user
    // left infinity on (auto-recommendation, separate from the user-built queue).
    if (isInfinity && currentTrack && !currentTrack.id.startsWith('local_') && !offlineModeOnly && isOnline) {
      isLoadingRadio = true;
      try {
        const newOnes = await smartQueueManager.getNextMultiSeedRadio(invoke, currentTrack, tracks,
          !constrainedNetwork(), () => valid() && isInfinity && isOnline && !offlineModeOnly);
        if (!valid() || !isInfinity || offlineModeOnly || !isOnline) return;
        if (newOnes.length > 0) {
          void selectTrack(tracks.length, [...tracks, ...newOnes], true);
          showToast(`Smart Autoplay: +${newOnes.length} tracks queued`);
        } else {
          resetPlaybackEnd();
        }
      } catch {
        if (valid()) resetPlaybackEnd();
      } finally {
        isLoadingRadio = false;
      }
    } else {
      resetPlaybackEnd();
    }
  }

  function resetPlaybackEnd() {
    syncLyricPos(0);
    currentStream = null;
    isPlaying = false;
    isBuffering = false;
    invoke('stop').catch(() => {});
    if (currentTrack) {
      syncNativeMediaSession(currentTrack, false, durationSecs, 0);
    }
  }

  let silentAudioEl: HTMLAudioElement | null = null;

  function initSilentAudio() {
    // Never create WebView HTML5 <audio> carrier on Android: it steals Android AudioFocus from native MediaSession!
    if (typeof window === 'undefined' || typeof document === 'undefined' || window.AndroidMediaBridge) return;
    if (!silentAudioEl) {
      try {
        silentAudioEl = document.createElement('audio');
        silentAudioEl.id = 'rmusic-smtc-carrier';
        // Minimal inaudible 1-sample WAV data URI
        silentAudioEl.src = 'data:audio/wav;base64,UklGRigAAABXQVZFZm10IBAAAAABAAEARKwAAIhYAQACABAAZGF0YQQAAAAAAA==';
        silentAudioEl.loop = true;
        silentAudioEl.volume = 0.001;
        silentAudioEl.setAttribute('aria-hidden', 'true');
        silentAudioEl.style.position = 'fixed';
        silentAudioEl.style.width = '0px';
        silentAudioEl.style.height = '0px';
        silentAudioEl.style.opacity = '0';
        silentAudioEl.style.pointerEvents = 'none';
        document.body.appendChild(silentAudioEl);
      } catch (e) {
        console.warn('Silent audio init error:', e);
      }
    }
  }

  function ensureSilentAudio(playing: boolean) {
    if (typeof window === 'undefined' || window.AndroidMediaBridge) return;
    try {
      initSilentAudio();
      if (silentAudioEl) {
        if (playing) {
          silentAudioEl.play().catch(() => {});
        } else {
          silentAudioEl.pause();
        }
      }
    } catch {}
  }

  let lastOsMediaTrackId: string | null = null;

  function syncNativeMediaSession(t: TrackInfo | null, playing: boolean, duration: number, pos: number) {
    if (typeof window !== 'undefined' && window.AndroidMediaBridge) {
      try {
        window.AndroidMediaBridge.updateMetadata(
          t?.title || 'RMusic',
          t?.artist || 'Unknown Artist',
          t?.album || 'RMusic',
          Math.floor(duration || 0),
          playing,
          t?.thumbnail_url || ''
        );
        window.AndroidMediaBridge.updatePlaybackState(playing, Math.floor(pos || 0));
      } catch (_e) {}
      return;
    }

    ensureSilentAudio(playing);

    if (t && t.id !== lastOsMediaTrackId) {
      lastOsMediaTrackId = t.id;
      invoke('set_media_metadata', {
        title: t.title,
        artist: t.artist,
        album: t.album || 'RMusic',
        coverUrl: t.thumbnail_url || null,
        durationSecs: duration > 0 ? duration : null,
      }).catch(() => {});
    }

    if (typeof navigator !== 'undefined' && 'mediaSession' in navigator && t) {
      try {
        navigator.mediaSession.metadata = new MediaMetadata({
          title: t.title,
          artist: t.artist,
          album: t.album || 'RMusic',
          artwork: t.thumbnail_url ? [
            { src: t.thumbnail_url, sizes: '96x96', type: 'image/jpeg' },
            { src: t.thumbnail_url, sizes: '128x128', type: 'image/jpeg' },
            { src: t.thumbnail_url, sizes: '256x256', type: 'image/jpeg' },
            { src: t.thumbnail_url, sizes: '512x512', type: 'image/jpeg' },
          ] : []
        });
        navigator.mediaSession.playbackState = playing ? 'playing' : 'paused';
        if ('setPositionState' in navigator.mediaSession && duration > 0) {
          navigator.mediaSession.setPositionState({
            duration: Math.max(1, duration),
            playbackRate: 1,
            position: Math.min(duration, Math.max(0, pos || 0))
          });
        }

        // Native Windows Background Toast Notification on track change when minimized
        if (!(window.AndroidMediaBridge) && playing && typeof document !== 'undefined' && document.hidden) {
          if ('Notification' in window && Notification.permission === 'granted') {
            try {
              new Notification(t.title, {
                body: `${t.artist}${t.album ? ' • ' + t.album : ''}`,
                icon: t.thumbnail_url || undefined,
                silent: true
              });
            } catch {}
          }
        }
      } catch (_e) {}
    }
  }

  onMount(() => {
    // Auto-detect updates (throttled inside checkForUpdates); silent on failure/offline.
    void refreshUpdate(false);
    try {
      const insetsRaw = window.AndroidMediaBridge?.getSafeAreaInsets?.();
      if (insetsRaw) {
        const parsed = JSON.parse(insetsRaw);
        if (typeof parsed?.top === 'number') {
          document.documentElement.style.setProperty('--safe-top', `${parsed.top}px`);
        }
        if (typeof parsed?.bottom === 'number') {
          document.documentElement.style.setProperty('--safe-bottom', `${parsed.bottom}px`);
        }
      }
    } catch {}

    // Purge legacy v3/v4 caches that may contain multi-hour video tracks
    if (typeof localStorage !== 'undefined') {
      try {
        for (let i = localStorage.length - 1; i >= 0; i--) {
          const k = localStorage.key(i);
          if (k && (k.startsWith('rmusic_home_feed_cache_v3_') || k.startsWith('rmusic_home_feed_cache_v4_'))) {
            localStorage.removeItem(k);
          }
        }
      } catch {}
    }

    // Broken covers everywhere fall back to the gradient placeholder (app.css .img-fallback).
    const onImgError = (e: Event) => {
      const img = e.target as HTMLImageElement;
      if (!img || img.tagName !== 'IMG' || img.dataset.broken) return;
      img.dataset.broken = 'true';
      const ph = document.createElement('div');
      ph.className = 'img-fallback';
      const ns = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(ns, 'svg');
      svg.setAttribute('width', '40%');
      svg.setAttribute('height', '40%');
      svg.setAttribute('viewBox', '0 0 24 24');
      svg.setAttribute('fill', 'none');
      svg.setAttribute('stroke', 'currentColor');
      svg.setAttribute('stroke-width', '1.6');
      svg.setAttribute('stroke-linecap', 'round');
      svg.setAttribute('stroke-linejoin', 'round');
      const note = document.createElementNS(ns, 'path');
      note.setAttribute('d', 'M9 18V5l12-2v13');
      const c1 = document.createElementNS(ns, 'circle');
      c1.setAttribute('cx', '6'); c1.setAttribute('cy', '18'); c1.setAttribute('r', '3');
      const c2 = document.createElementNS(ns, 'circle');
      c2.setAttribute('cx', '18'); c2.setAttribute('cy', '16'); c2.setAttribute('r', '3');
      svg.append(note, c1, c2);
      ph.append(svg);
      const parent = img.parentElement;
      if (parent) {
        if (getComputedStyle(parent).position === 'static') parent.style.position = 'relative';
        img.after(ph);
      }
    };
    document.addEventListener('error', onImgError, true);
    // Crash-log sink: JS errors land in app_data/logs/js_errors.log so failures
    // on user devices can be diagnosed without a third-party SDK.
    const logJsError = (msg: string) => {
      invoke('append_crash_log', { message: msg }).catch(() => {});
    };
    const onWindowError = (e: ErrorEvent) => logJsError(`error: ${e.message} @ ${e.filename}:${e.lineno}`);
    const onUnhandledRejection = (e: PromiseRejectionEvent) => {
      const r = e.reason;
      logJsError(`unhandledrejection: ${r instanceof Error ? (r.stack || r.message) : String(r)}`);
    };
    window.addEventListener('error', onWindowError);
    window.addEventListener('unhandledrejection', onUnhandledRejection);
    if (typeof localStorage !== 'undefined' && !localStorage.getItem('rmusic_onboarded')) {
      showOnboarding = true;
    }
    // Restore only after Supabase identifies which local profile to read.

    // Handoff: listen on the shared broadcast topic for "continue here?" prompts.
    const acceptHandoff = (p: HandoffPayload) => {
      // Stale prompt (> 60s) — ignore.
      if (Date.now() - (p.sent_at || 0) > 60_000) return;
      handoffPrompt = p;
      if (handoffTimeout) clearTimeout(handoffTimeout);
      handoffTimeout = setTimeout(() => (handoffPrompt = null), 12_000);
    };
    const stopHandoffListen = deviceSyncMgr.listenForHandoff(acceptHandoff);

    // Check RMusic Cloud (Supabase) account status & connect Realtime
    async function handleRemoteCommand(cmd: ConnectCommand) {
      if (!cmd || typeof cmd !== 'object') return;
      if (cmd.type === 'transfer' || cmd.type === 'play_track') {
        const list = Array.isArray(cmd.queue) ? cmd.queue.slice(0, 500) : [];
        const payload = transferQueue(list, cmd.queueIndex ?? -1, cmd.track);
        if (!payload) return;
        const start = cmd.type === 'transfer' && Number.isFinite(cmd.positionSecs)
          ? Math.max(0, Math.min(86400, cmd.positionSecs ?? 0)) : 0;
        await receiveTrack(cmd.track, payload.queue, payload.queueIndex, start,
          cmd.type === 'transfer' && cmd.isPlaying === false);
      } else if (cmd.type === 'toggle_play') {
        await togglePlay();
      } else if (cmd.type === 'pause') {
        if (isBuffering) pauseLoading();
        else if (isPlaying) await togglePlay();
      } else if (cmd.type === 'next') {
        await handleNext();
      } else if (cmd.type === 'prev') {
        handlePrev();
      } else if (cmd.type === 'seek') {
        if (typeof cmd.seconds === 'number' && Number.isFinite(cmd.seconds)) {
          await seek(Math.max(0, Math.min(86400, cmd.seconds)));
        }
      } else if (cmd.type === 'volume') {
        if (typeof cmd.volume === 'number' && Number.isFinite(cmd.volume)) {
          setVolume(Math.max(0, Math.min(1, cmd.volume)));
        }
      }
      if (currentTrack) {
        broadcastPlaybackState({
          isPlaying,
          track: currentTrack,
          positionSecs: Math.floor(positionSecs || 0),
          durationSecs: Math.floor(durationSecs || 0),
          volume
        }, true);
      }
    }

    let profile: string | null | undefined;
    function applyCloudAccountState(acc: { loggedIn: boolean; userId: string | null; username: string | null }) {
      if (profile === acc.userId) return;
      const switching = profile !== undefined;
      profile = acc.userId;
      deviceSyncMgr.setHandoffScope(acc.loggedIn && acc.userId ? acc.userId : null);
      if (switching) {
        showMobileNowPlaying = false;
        showZenPlayer = false;
        handoffPrompt = null;
        if (handoffTimeout) clearTimeout(handoffTimeout);
        playRequestId++;
        playAbortController?.abort();
        resetPlaybackEnd();
        currentTrack = null;
        currentStream = null;
        tracks = [];
        queueIndex = -1;
        syncRustQueue(false);
        lastRemovedQueueItem = null;
        searchQuery = '';
        mobileActionTrack = activeMenuTrack = null;
        toggleGeneration++;
        isTogglingPlay = false;
        resumeAfterDisconnect = null;
        isLoadingRadio = false;
        moodRequest++;
        loadingMood = null;
        clearSleepTimer();
        downloadedTracks = indexDownloads(downloadedTracks);
        repeatMode = 'off';
        shuffleMode = 'off';
        smartQueueManager.resetSession();
        sessionMetrics = emptyMetrics();
        pendingFirstAudio = null;
        heardSecs = 0;
        stalled = false;
        topPicksCurated = [];
        dailyMixes = [];
        invalidateSearch();
        durationSecs = 0;
        isBuffering = false;
        isLiked = false;
        viewingLocalPlaylist = null;
        selectedTrackForModal = null;
        personalizedShelves = [];
        remoteTargetDeviceId = null;
        disconnectRealtime();
      }
      homeFeed = { shelves: [], tracks: [], albums: [], artists: [], playlists: [] };
      homeCurator.reloadProfile(appSettings.music_region || 'ID');
      tasteProfile.reload();
      personalizationPaused = false;
      tasteVersion++;
      settings = library.getSettings();
      recentSearches = loadJSON<string[]>(accountKey(RECENT_SEARCHES_KEY)) ?? [];
      restoreQueue();
      restorePlaybackSession();
      invoke('set_queue_repeat', { mode: repeatMode }).catch(err => console.warn('Gagal memulihkan mode ulang', err));
      refreshLibrary();
      loadHomeFeed();
      isYtLoggedIn = acc.loggedIn;
      if (acc.userId) {
        const scope = accountRevision();
        // Avoid calling Supabase inside its own auth callback.
        setTimeout(() => {
          if (scope !== accountRevision()) return;
          const version = settingsVersion;
          syncCloudLibrary((state: CloudUserStatePayload) => {
            void bootReady.then(() => {
              if (scope === accountRevision() && version === settingsVersion) applyCloudSettings(state.settings);
            });
          }).then(refreshLibrary).catch(e => console.warn('Sinkronisasi awal tertunda', e));
        }, 0);
      }
      ytAccountInfo = acc.loggedIn
        ? { name: acc.username, email: acc.username ? `@${acc.username}` : 'Cloud Sync Aktif', avatar: null }
        : {};
      if (acc.loggedIn && acc.userId) {
        connectRealtime(acc.userId, {
          onDevicesChange: (devices) => {
            connectDevices = devices;
            if (remoteTargetDeviceId) {
              const target = devices.find(d => d.deviceId === remoteTargetDeviceId);
              if (!target) {
                isPlaying = false;
                currentStream = null;
                remoteTargetDeviceId = null;
              }
            }
          },
          onRemoteState: (st: RemotePlaybackState) => {
            if (remoteTargetDeviceId !== st.deviceId) return;
            isPlaying = st.isPlaying;
            if (!isScrubbing) {
              const delay = st.isPlaying ? Math.min(2, Math.max(0, Date.now() - st.sentAt) / 1000) : 0;
              positionSecs = Math.min(st.durationSecs > 0 ? st.durationSecs : Infinity, Math.max(0, st.positionSecs + delay));
            }
            if (st.durationSecs > 0) {
              durationSecs = st.durationSecs;
            }
            if (typeof st.volume === 'number') {
              volume = st.volume;
            }
            if (validQueueTrack(st.track) && st.track.id !== currentTrack?.id) {
              queueIndex = trackSlot(tracks, queueIndex + 1, st.track.id);
              currentTrack = st.track;
              isLiked = favoriteTracks.some(f => f.id === st.track!.id);

            }
          },
          onCommand: (cmd) => {
            void handleRemoteCommand(cmd);
          },
          onStatusChange: (status) => {
            connectStatus = status;
          }
        });
      } else {
        disconnectRealtime();
        connectDevices = [];
        connectStatus = 'disconnected';
        remoteTargetDeviceId = null;
      }
    }
    const unsubCloudAuth = onCloudAuthChange((acc) => {
      applyCloudAccountState(acc);
    });

    // Single-flight bootstrap IPC to load settings and downloads in one turn
    const bootDownloads = downloadRequest;
    const bootVersion = settingsVersion;
    const bootReady = invoke<{ settings: AppSettings; downloaded_tracks: DownloadedTrackInfo[]; yt_logged_in: boolean }>('bootstrap_app').then((boot) => {
      if (boot.downloaded_tracks && bootDownloads === downloadRequest) {
        downloadedTracks = indexDownloads(boot.downloaded_tracks);
      }
      if (boot.settings && bootVersion === settingsVersion) {
        const st = boot.settings;
        if (st.download_quality === 'highest') st.download_quality = 'high';
        if (st.ambient_mesh_mode === 'animated') st.ambient_mesh_mode = 'fluid';
        const prevReg = appSettings.music_region || 'ID';
        const loadedReg = st.music_region || 'ID';
        saveString('rmusic_saved_region', loadedReg);
        if (loadedReg !== prevReg) {
          selectHomeFilter('all', true);
        }
        const savedCrossfade = loadString('rmusic_crossfade');
        if (savedCrossfade !== null) {
          st.crossfade_seconds = Number(savedCrossfade) || 0;
        }
        const savedNorm = loadString('rmusic_eq_norm');
        const normEnabled = savedNorm !== null ? savedNorm === 'true' : !!st.audio_normalization;
        st.audio_normalization = normEnabled;
        appSettings = st;
        void refreshStreamingPolicy().catch(() => {});
        invoke('set_audio_normalization', { enabled: normEnabled }).catch(() => {});
      }
    }).catch(() => {
      refreshDownloads();
    });

    // Listen to System Tray commands (Windows desktop)
    const unlistenTrayNext = listen('tray://next', () => handleNext());
    const unlistenTrayPrev = listen('tray://prev', () => handlePrev());

    // Re-apply the quality ceiling when the network type changes mid-session.
    const netConn: any = (navigator as any).connection;
    let qualityTimer: ReturnType<typeof setTimeout>;
    const onNetConnChange = () => {
      clearTimeout(qualityTimer);
      qualityTimer = setTimeout(() => {
        void refreshStreamingPolicy().catch(() => {});
      }, constrainedNetwork() ? 200 : 2500);
    };
    if (netConn?.addEventListener) {
      netConn.addEventListener('change', onNetConnChange);
    }

    // Request desktop notification permission for background track change toasts
    if (typeof window !== 'undefined' && 'Notification' in window && Notification.permission === 'default' && !(window.AndroidMediaBridge)) {
      Notification.requestPermission().catch(() => {});
    }

    // Auto-unlock WebAudio stream on user interaction so Windows SMTC & Taskbar media buttons bind immediately
    const unlockSilentAudio = () => {
      initSilentAudio();
    };
    window.addEventListener('pointerdown', unlockSilentAudio, { passive: true });
    window.addEventListener('keydown', unlockSilentAudio, { passive: true });

    // Register Windows SMTC & Web MediaSession action handlers (Taskbar Thumbnail Prev/Play/Pause/Next buttons)
    if (!window.AndroidMediaBridge && typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
      try {
        navigator.mediaSession.setActionHandler('play', () => { if (!isPlaying && !isBuffering) void togglePlay(); });
        navigator.mediaSession.setActionHandler('pause', () => { if (isBuffering) pauseLoading(); else if (isPlaying) void togglePlay(); });
        navigator.mediaSession.setActionHandler('previoustrack', () => { handlePrev(); });
        navigator.mediaSession.setActionHandler('nexttrack', () => { handleNext(); });
        navigator.mediaSession.setActionHandler('stop', () => { if (isBuffering) pauseLoading(); else if (isPlaying) void togglePlay(); });
        navigator.mediaSession.setActionHandler('seekbackward', (details) => {
          seek(Math.max(0, positionSecs - (details.seekOffset || 10)));
        });
        navigator.mediaSession.setActionHandler('seekforward', (details) => {
          seek(Math.min(durationSecs, positionSecs + (details.seekOffset || 10)));
        });
        navigator.mediaSession.setActionHandler('seekto', (details) => {
          if (details.seekTime != null) seek(details.seekTime);
        });
      } catch {}
    }

    // A focus loss or unplug can arrive while the decoder is opening.
    // Cancel that request without losing the position needed on focus gain.
    window.__handleMediaKey = (action: string, arg?: number) => {
      if (action === 'pause' && !remoteTargetDeviceId && currentTrack &&
          (isBuffering || playerPhase === 'error')) {
        pauseLoading();
        return;
      }
      const intent = ++nativeIntent;
      if (action === 'play') {
        const request = playRequestId;
        void Promise.resolve(pendingStop).then(() => {
          if (intent === nativeIntent && request === playRequestId && !isPlaying && !isBuffering) void togglePlay();
        });
      } else if (action === 'pause') {
        if (isPlaying) togglePlay();
      } else if (action === 'next') {
        handleNext();
      } else if (action === 'previous') {
        handlePrev();
      } else if (action === 'seek' && arg != null) {
        seek(arg);
      }
    };

    let listeningAt = 0;
    let listeningSeconds = 0;
    let listeningTrack = '';
    const flushListening = () => {
      if (listeningSeconds > 0) addListening(listeningSeconds, 0);
      listeningSeconds = 0;
    };
    // Persist playback checkpoint when the page is hidden or closed.
    const saveCheckpointOnHide = () => { flushListening(); savePlaybackSession(true); };
    window.addEventListener('pagehide', saveCheckpointOnHide);
    const onVisChange = () => {
      pageVisible = !document.hidden;
      if (document.visibilityState === 'hidden') {
        saveCheckpointOnHide();
      } else if (document.visibilityState === 'visible' && isYtLoggedIn) {
        if (connectStatus === 'connected') requestDeviceDiscovery();
        else reconnectRealtime();
      }
    };
    document.addEventListener('visibilitychange', onVisChange);

    window.__onAndroidBackPressed = () => {
      if (driving) { driving = false; return true; }
      if (activeMenuTrack) {
        closeTrackMenu();
        return true;
      }
      if (mobileActionTrack) {
        mobileActionTrack = null;
        return true;
      }
      if (showSleepTimerModal) {
        showSleepTimerModal = false;
        return true;
      }
      if (showYtAccountModal) {
        showYtAccountModal = false;
        return true;
      }
      if (showListenTogetherModal) {
        showListenTogetherModal = false;
        return true;
      }
      if (showDeviceSyncModal) {
        showDeviceSyncModal = false;
        return true;
      }
      if (showCreatePlaylistModal) {
        showCreatePlaylistModal = false;
        return true;
      }
      if (showImportYtModal) {
        showImportYtModal = false;
        return true;
      }
      if (showAddToPlaylistModal) {
        showAddToPlaylistModal = false;
        return true;
      }
      if (showAudioFxModal) {
        showAudioFxModal = false;
        return true;
      }
      if (showConnectedDevicesModal) {
        showConnectedDevicesModal = false;
        return true;
      }
      if (showStatsModal) {
        showStatsModal = false;
        return true;
      }
      if (showSettingsModal) {
        if (settingsSubPage) {
          settingsSubPage = null;
          return true;
        }
        showSettingsModal = false;
        return true;
      }
      if (showMobileNowPlaying) {
        backFromMobilePlayer();
        return true;
      }
      if (showLyricsPanel) {
        showLyricsPanel = false;
        return true;
      }
      if (showZenPlayer) {
        showZenPlayer = false;
        return true;
      }
      if (viewingLocalPlaylist) {
        viewingLocalPlaylist = null;
        restoreMainScroll(activeNav === 'library' && librarySubTab === 'all' ? savedLibraryRootScroll : 0);
        return true;
      }
      if (activeNav === 'library' && librarySubTab !== 'all') {
        librarySubTab = 'all';
        restoreMainScroll(savedLibraryRootScroll);
        return true;
      }
      if (navHistory.length > 0) {
        goBack();
        return true;
      }
      if (activeNav !== 'home') {
        navigateTo('home');
        return true;
      }
      return false;
    };

    try {
      const savedVol = loadString('rmusic_volume');
      if (savedVol !== null) {
        const parsedVol = Number(savedVol);
        if (Number.isFinite(parsedVol)) {
          volume = Math.max(0, Math.min(1, parsedVol));
        }
      }
      invoke('set_volume', { volume: getNormalizedVolume(volume) }).catch(() => {});
      const { activePreset: _preset, ...eq } = readEq(loadString);
      const { eqEnabled, bass, mid, treble, preamp, bands, crossfeed, balance } = eq;
      isDspActive =
        (eqEnabled && (bass !== 0 || mid !== 0 || treble !== 0 || preamp !== 0 || bands.some(v => Math.abs(v) > 0.05))) ||
        crossfeed >= 0.01 || Math.abs(balance) >= 0.01;
      writeEq(eq).catch(() => showToast('Could not restore EQ'));
      const spd = Number(loadString('rmusic_speed') || 1.0);
      if (spd > 0 && spd !== 1.0) {
        invoke('set_playback_speed', { speed: spd }).catch(() => {});
      }
    } catch {}

    const handleResize = () => {
      if (isMiniPiP) {
        isMobile = false;
        isCompactViewport = false;
        return;
      }
      isCompactViewport = window.innerWidth < 768;
      isMobile = isCompactViewport || /android|iphone|ipad|mobile/i.test(navigator.userAgent);
    };
    handleResize();
    window.addEventListener('resize', handleResize);
    window.addEventListener('keydown', handleKeydown);
    if (isMac) window.addEventListener('wheel', trackpad, { passive: true });
    window.addEventListener('click', closeTrackMenu);
    const onOnline = () => {
      isOnline = true;
      onNetConnChange();
      const pending = resumeAfterDisconnect;
      resumeAfterDisconnect = null;
      if (pending && pending.id === currentTrack?.id && pending.request === playRequestId &&
          Date.now() - pending.at < 120000 && !isPlaying && !isBuffering && !remoteTargetDeviceId && !offlineModeOnly) {
        void togglePlay();
      }
      if (isYtLoggedIn) {
        flushCloudSyncIfDirty().then(refreshLibrary).catch(e => console.warn('Sinkronisasi tertunda', e));
        if (connectStatus === 'connected') requestDeviceDiscovery();
        else reconnectRealtime();
      }
    };
    const onOffline = () => {
      isOnline = false;
      void refreshStreamingPolicy().catch(() => {});
    };
    window.addEventListener('online', onOnline);
    window.addEventListener('offline', onOffline);

    const unlistenState = listen<PlayerStateUpdate>('player://state-update', (event) => {
      if (remoteTargetDeviceId) return;
      const u = event.payload;
      if (!currentStream && (isBuffering || playerPhase === 'paused')) return;
      if (currentTrack && u.track_id && u.track_id !== currentTrack.id && u.track_id !== currentStream?.video_id) {
        return;
      }
      const now = performance.now();
      if (currentStream && currentTrack && u.track_id === currentTrack.id) {
        if (u.is_playing && !u.is_buffering) {
          if (pendingFirstAudio !== null) {
            sessionMetrics.starts++;
            sessionMetrics.startupMs += now - pendingFirstAudio;
            pendingFirstAudio = null;
            smartQueueManager.logTrackPlayed(currentTrack);
            tasteProfile.recordPlayStart(currentTrack);
            tasteVersion++;
          } else if (listeningAt && listeningTrack === u.track_id && !isScrubbing) {
            heardSecs += Math.min(1, (now - listeningAt) / 1000);
          }
          stalled = false;
        } else if (u.is_buffering && !isScrubbing && pendingFirstAudio === null && !stalled && heardSecs > 0) {
          stalled = true;
          sessionMetrics.stalls++;
        }
      }
      if (u.is_playing && !u.is_buffering && u.track_id) {
        if (listeningTrack !== u.track_id) {
          flushListening();
          addListening(0, 1);
          listeningTrack = u.track_id;
        } else if (listeningAt) {
          listeningSeconds += Math.min(1, (now - listeningAt) / 1000);
          if (listeningSeconds >= 30) flushListening();
        }
        listeningAt = now;
      } else if (listeningAt) {
        flushListening();
        listeningAt = 0;
        if (u.is_ended) listeningTrack = '';
      }
      const wasPlaying = isPlaying;
      if (!isScrubbing) {
        if (!currentTrack || u.track_id === currentTrack.id || u.track_id === currentStream?.video_id) {
          syncLyricPos(Number(u.position_secs) || 0);
          if (u.duration_secs > 0) {
            durationSecs = u.duration_secs;
          } else if (durationSecs <= 0 && currentTrack?.duration_secs && currentTrack.duration_secs > 0) {
            durationSecs = currentTrack.duration_secs;
          }
        }
      }
      isPlaying = u.is_playing;
      isBuffering = u.is_buffering;
      reservePercent = u.reserve_percent ?? 0;
      if (currentStream?.video_id === u.track_id && u.stream_itag > 0 && u.stream_bitrate > 0 &&
          (currentStream.itag !== u.stream_itag || currentStream.bitrate !== u.stream_bitrate ||
           currentStream.mime_hint !== u.stream_mime_hint)) {
        currentStream = { ...currentStream, itag: u.stream_itag, bitrate: u.stream_bitrate,
          mime_hint: u.stream_mime_hint };
      }
      if (u.player_state) playerPhase = u.player_state;
      if (u.is_playing && errorMsg === lastPlaybackError) errorMsg = null;
      lastPlaybackError = u.last_error ?? null;
      if (u.last_error && u.player_state === 'error') {
        errorMsg = u.last_error;
      }
      if (u.track_id && (!currentTrack || currentTrack.id !== u.track_id)) {
        const found = tracks.find(t => t.id === u.track_id);
        if (found) {
          currentTrack = found;
          refreshAfterPlay();

        }
      }
      // Feature 1: Automatic Next-Track Pre-caching (positionSecs >= 70% or remaining <= 35s)
      const nextIdx = queueIndex + 1;
      if (
        u.is_playing &&
        appSettings.prefetch_next && !offlineModeOnly && isOnline && !constrainedNetwork() &&
        durationSecs > 10 &&
        positionSecs >= 1.0 &&
        nextIdx < tracks.length
      ) {
        const nextTrack = tracks[nextIdx];
        if (nextTrack && prefetchedTrackId !== nextTrack.id) {
          const remaining = durationSecs - positionSecs;
          const ratio = positionSecs / durationSecs;
          if (ratio >= 0.70 || remaining <= 35) {
            prefetchedTrackId = nextTrack.id;
            prefetchNextTrack(nextTrack);
          }
        }
      }
      const transition = transitionSeconds(appSettings.crossfade_seconds, currentTrack,
        tracks[nextIdx] ?? (repeatMode === 'all' ? tracks[0] : undefined));
      if (
        transition > 0 &&
        repeatMode !== 'one' && sleepTimerMinutes !== -1 && !isScrubbing &&
        (nextIdx < tracks.length || (repeatMode === 'all' && tracks.length > 1)) &&
        !u.is_ended && wasPlaying &&
        u.is_playing &&
        durationSecs > 15 &&
        positionSecs >= durationSecs - transition &&
        !isCrossfading
      ) {
        isCrossfading = true;
        const valid = beginPlaybackIntent();
        void coreNextIndex().then(target => {
          if (target !== null && valid() && isPlaying && !isScrubbing) {
            return selectTrack(target, undefined, true);
          }
        }).finally(() => { isCrossfading = false; });
      }
      // Clean end is now decided solely by the core (PlayerPhase::Ended). No
      // position-based near-end heuristic here: it made pauses near the end and
      // metadata drift look like track completion and auto-advanced (C03).
      const isTrackDone = u.is_ended === true;
      // Only react to end-of-track ticks that belong to the current track: the audio thread
      // keeps reporting the previous (ended/errored) track while the next one resolves, and
      // those stale ticks would advance/replay the new track immediately.
      if (
        currentTrack &&
        isTrackDone &&
        (u.track_id === currentTrack.id || u.track_id === currentStream?.video_id) &&
        !isCrossfading && !isBuffering && lastEndedTrackId !== currentTrack.id
      ) {
        lastEndedTrackId = currentTrack.id;
        handleTrackEnded();
      }
      // Persist compact playback checkpoint & broadcast RMusic Connect presence
      if (u.is_playing && !isScrubbing) savePlaybackSession();
      if (isYtLoggedIn && !remoteTargetDeviceId) {
        updateConnectPresence({
          isPlaying: u.is_playing,
          trackId: currentTrack?.id,
          trackTitle: currentTrack?.title,
          trackArtist: currentTrack?.artist,
          trackThumb: currentTrack?.thumbnail_url,
          durationSecs: Math.floor(durationSecs || 0),
          volume
        });
        if (currentTrack && u.is_playing) {
          broadcastPlaybackState({
            isPlaying: u.is_playing,
            track: currentTrack,
            positionSecs: Math.floor(positionSecs || 0),
            durationSecs: Math.floor(durationSecs || 0),
            volume
          });
        }
      }
    });

    const unlistenDl = listen<DownloadProgress>('download://progress', (event) => {
      progressRevision++;
      const p = event.payload;
      if (p.status === 'Completed') {
        activeDownloads = activeDownloads.filter(d => d.video_id !== p.video_id);
        refreshDownloads();
        showToast(`Saved offline: "${p.title}"`);
      } else if (p.status === 'Failed') {
        activeDownloads = activeDownloads.filter(d => d.video_id !== p.video_id);
        showToast(`Download failed: "${p.title}"`);
      } else {
        const idx = activeDownloads.findIndex(d => d.video_id === p.video_id);
        if (idx >= 0) {
          activeDownloads[idx] = p;
        } else {
          activeDownloads.push(p);
        }
      }
    });

    // Hardware back button handler for Android
    const unlistenBack = listen('tauri://back-button', () => {
      window.__onAndroidBackPressed?.();
    });

    const unlistenRecoveryExhausted = listen<string>('player://recovery-exhausted', (event) => {
      const failedTrackId = event.payload;
      if (currentStream && currentTrack && currentTrack.id === failedTrackId && lastEndedTrackId !== failedTrackId) {
        if (!isOnline) resumeAfterDisconnect = { id: failedTrackId, request: playRequestId, at: Date.now() };
        lastEndedTrackId = failedTrackId;
        currentStream = null;
        isBuffering = isPlaying = false;
        syncNativeMediaSession(currentTrack, false, durationSecs, positionSecs);
        showToast('Stream terputus. Tekan Play untuk melanjutkan.');
      }
    });

    return () => {
      flushListening();
      unlistenState.then(f => f());
      unlistenDl.then(f => f());
      unlistenBack.then(f => f());
      unlistenRecoveryExhausted.then(f => f());
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('keydown', handleKeydown);
      if (isMac) window.removeEventListener('wheel', trackpad);
      window.removeEventListener('error', onWindowError);
      window.removeEventListener('unhandledrejection', onUnhandledRejection);
      stopHandoffListen();
      unsubCloudAuth();
      disconnectRealtime();
      unlistenTrayNext.then(f => f());
      unlistenTrayPrev.then(f => f());
      if (netConn?.removeEventListener) netConn.removeEventListener('change', onNetConnChange);
      clearTimeout(qualityTimer);
      window.removeEventListener('online', onOnline);
      window.removeEventListener('offline', onOffline);
      if (handoffTimeout) clearTimeout(handoffTimeout);
      window.removeEventListener('click', closeTrackMenu);
      window.removeEventListener('pagehide', saveCheckpointOnHide);
      document.removeEventListener('visibilitychange', onVisChange);
      document.removeEventListener('error', onImgError, true);
      window.removeEventListener('pointerdown', unlockSilentAudio);
      window.removeEventListener('keydown', unlockSilentAudio);
      clearSleepTimer();
      if (searchDebounceTimer) clearTimeout(searchDebounceTimer);
    };
  });
</script>

<svelte:body class:overflow-hidden={showMobileNowPlaying || !!mobileActionTrack || showStatsModal || showAudioFxModal || showConnectedDevicesModal || showSettingsModal || showCreatePlaylistModal || showImportYtModal || showYtAccountModal || showOnboarding} />

<div class="relative flex h-[100dvh] w-screen overflow-hidden flex-col bg-abyss text-[#f5f5f5] font-sans antialiased select-none">
  <AmbientBackground settings={appSettings} coverUrl={currentTrack?.thumbnail_url} />

  <!-- MAIN APP CONTAINER -->
  <div class="relative z-10 flex h-full w-full flex-row text-base bg-transparent">
    <!-- FULL-HEIGHT LEFT SIDEBAR: Adaptive Library Dock (Desktop only) -->
    {#if !isCompactViewport}
      <AppSidebar
        {activeNav}
        {librarySubTab}
        {viewingLocalPlaylist}
        {downloadedTracks}
        {favoriteTracks}
        localPlaylists={localPlaylists}
        {savedAlbums}
        {savedArtists}
        onNavigate={(nav, subTab) => {
          const targetSubTab = (subTab || 'all') as any;
          navigateTo(nav as any);
          if (nav === 'library') librarySubTab = targetSubTab;
        }}
        onOpenLikedSongs={openLikedSongs}
        onOpenDownloads={openDownloads}
        onOpenLocalPlaylist={openLocalPlaylist}
        onOpenCreatePlaylist={() => {
          createPlaylistInput = '';
          showCreatePlaylistModal = true;
        }}
        onOpenImportModal={() => {
          showImportYtModal = true;
        }}
        onOpenListenTogether={() => {
          showListenTogetherModal = true;
        }}
        onOpenSettings={() => {
          settingsSubPage = null;
          showSettingsModal = true;
        }}
        onDropTrackToPlaylist={(playlistId, track) => {
          library.addToPlaylist(playlistId, track);
          const updated = library.get().playlists.find(p => p.id === playlistId);
          if (updated) syncPlaylistToCloud(updated, 'tracks');
          tasteProfile.recordTrackEvent(track, 'explicit_playlist');
          refreshLibrary();
          const plName = localPlaylists.find(p => p.id === playlistId)?.name || 'Playlist';
          showToast(`Added "${track.title}" to "${plName}"`);
        }}
      />
    {/if}

    <!-- RIGHT WORKSPACE COLUMN: Header + Main Scroll Viewport + Right Drawer -->
    <div class="relative flex flex-1 flex-col min-w-0 h-full overflow-hidden bg-transparent">
      <!-- TOP HEADER -->
      <AppHeader
        {isDetailView}
        isScrolled={isMainScrolled}
        ambientMeshMode={appSettings.ambient_mesh_mode}
        navHistoryLength={navHistory.length}
        navForwardHistoryLength={navForwardHistory.length}
        hasViewingLocalPlaylist={!!viewingLocalPlaylist}
        {activeNav}
        {greeting}
        {userDisplayName}
        {offlineModeOnly}
        {isOnline}
        bind:searchQuery
        {suggestions}
        downloadedCount={downloadedTracks.length}
        {isYtLoggedIn}
        {ytAccountInfo}
        onOpenSettings={() => {
          settingsSubPage = null;
          showSettingsModal = true;
        }}
        onGoBack={goBack}
        onGoForward={goForward}
        onOpenStats={() => (showStatsModal = true)}
        onSearchInput={handleSearchInput}
        onExecuteSearch={(q) => executeSearch(q)}
        onClearSearch={() => { searchQuery = ''; invalidateSearch(); }}
        onNavigateTo={(nav) => navigateTo(nav as any)}
        onOpenYtSync={() => (showYtAccountModal = true)}
        onOpenImport={() => (showImportYtModal = true)}
        onOpenListenTogether={() => (showListenTogetherModal = true)}
        onOpenCreatePlaylist={openCreatePlaylistDialog}
        onToggleMiniPiP={toggleMiniPiP}
        onWindowMinimize={() => invoke('window_minimize')}
        onWindowMaximize={() => invoke('window_maximize')}
        onWindowClose={() => invoke('window_close')}
      />

      <!-- SEAMLESS APPLE MUSIC SPLIT-PANE BODY -->
      <div class="flex flex-1 overflow-hidden min-h-0 relative">
        <!-- CENTER MAIN CONTENT AREA: Container-query responsive viewport -->
        <main
          bind:this={mainScrollEl}
          onscroll={() => {
            lastMainScrollTop = mainScrollEl?.scrollTop || 0;
            isMainScrolled = lastMainScrollTop > 16;
          }}
          class="min-w-0 flex-1 @container flex flex-col overflow-y-auto thin-scrollbar relative bg-transparent min-h-0"
        >
        <!-- Dynamic Content Router (Responsive padding & scaling) -->
        <div class="flex-1 w-full max-w-[1440px] mx-auto px-5 sm:px-7 lg:px-10 pt-4 sm:pt-6 space-y-7 md:space-y-9 pb-48 md:pb-32">
          <!-- ERROR BANNER -->
          {#if errorMsg}
            <div class="flex items-center justify-between rounded-2xl border border-rose-500/30 bg-rose-500/10 p-4 text-base text-rose-300">
              <span>{errorMsg}</span>
              <span class="flex items-center gap-2">
                {#if currentTrack}
                  <button type="button" onclick={() => { errorMsg = null; void selectTrack(queueIndex, undefined, true); }} class="rounded-lg px-3 py-1.5 text-sm font-semibold text-white/85 hover:bg-white/10">Coba lagi</button>
                  <button type="button" onclick={() => { errorMsg = null; void handleNext(); }} class="rounded-lg px-3 py-1.5 text-sm font-semibold text-white/85 hover:bg-white/10">Lewati</button>
                {/if}
                <button type="button" aria-label="Tutup pesan error" onclick={() => (errorMsg = null)} class="text-white/60 hover:text-white"><Icon name="x" size={13} /></button>
              </span>
            </div>
          {/if}

          <!-- VIEW: HOME -->
          {#key activeNav}
          <div class="animate-view-enter">
          {#if activeNav === 'home'}
            <ErrorBoundary name="Home">
            <div class="mb-4 flex gap-2 overflow-x-auto no-scrollbar text-xs font-semibold">
              <button class="shrink-0 rounded-full bg-white text-black px-4 py-3" onclick={() => usePersonalMix('play')}>Play my mix</button>
              <button class="shrink-0 rounded-full bg-panel px-4 py-3" onclick={() => usePersonalMix('save')}>Save mix</button>
              <button class="shrink-0 rounded-full bg-panel px-4 py-3" onclick={() => usePersonalMix('download')}>Smart Download · 5</button>
              <button class="shrink-0 rounded-full bg-panel px-4 py-3" onclick={() => driving = true}>Car mode</button>
            </div>
            <HomeView
              currentRegion={appSettings.music_region || 'ID'}
              {greeting}
              {userDisplayName}
              {currentHomeFilter}
              {isLoadingHome}
              {realRecentlyPlayed}
              homeFeed={visibleFeed}
              {currentTrack}
              {isPlaying}
              {onRepeatShelfTracks}
              {allTimeTopTracks}
              {totalLifetimePlays}
              topPicksCurated={visiblePicks}
              dailyMixes={visibleMixes}
              personalizedShelves={visibleShelves}
              {isYtLoggedIn}
              {activeMood}
              {loadingMood}
              onPlayMoodStation={(k, t) => playMoodStation(k, t, true)}
              onOpenMoodStation={(k, t) => openMoodStation(k, t)}
              onPlayCollection={(id) => playCollection(id)}
              onOpenYtSync={() => (showYtAccountModal = true)}
              onSelectHomeFilter={selectHomeFilter}
              onPlaySingle={(t, l) => playSingle(t, l)}
              onTrackMenu={(t, e) => openTrackMenu(t, e)}
              onOpenLocalPlaylist={openLocalPlaylist}
              onPlayDailyMix={playDailyMix}
              onNavigateToArtist={navigateToArtist}
              onNavigateToCollection={(id) => navigateTo('collection', id)}
              onRefreshHome={() => {
                selectHomeFilter(currentHomeFilter, true);
                showToast('Refreshing home recommendations...');
              }}
            />
            </ErrorBoundary>

          <!-- VIEW: EXPLORE (Tab 2 Blueprint: Mood, Charts, New Releases) -->
          {:else if activeNav === 'explore'}
            <ErrorBoundary name="Explore">
            {#await loadExploreView()}
              <div role="status" class="p-5 text-sm text-muted-fg">Loading…</div>
            {:then { default: ExploreView }}
            <ExploreView
              currentRegion={appSettings.music_region || 'ID'}
              {homeFeed}
              {dailyMixes}
              {personalizedShelves}
              {currentTrack}
              {isPlaying}
              {activeMood}
              {loadingMood}
              onPlayMoodStation={(k, t) => playMoodStation(k, t, true)}
              onOpenMoodStation={(k, t) => openMoodStation(k, t)}
              onPlayCollection={(id) => playCollection(id)}
              onNavigateToCollection={(id) => navigateTo('collection', id)}
              onSelectBrowseCategory={selectBrowseCategory}
              onPlaySingle={(t, l) => playSingle(t, l)}
              onOpenLocalPlaylist={openLocalPlaylist}
              onNavigateToArtist={navigateToArtist}
              onTrackMenu={(t, e) => openTrackMenu(t, e)}
            />
            {/await}
            </ErrorBoundary>

          <!-- VIEW: SEARCH -->
          {:else if activeNav === 'search'}
            <ErrorBoundary name="Pencarian">
            <SearchView
              {searchFilter}
              {isSearching}
              {searchResult}
              {recentSearches}
              {browseCategories}
              {currentTrack}
              {isPlaying}
              {downloadedTracks}
              isLiked={(id) => favoriteTracks.some(f => f.id === id)}
              onSetSearchFilter={(f) => (searchFilter = f)}
              onClearRecentSearches={clearRecentSearches}
              onExecuteSearch={executeSearch}
              onRemoveRecentSearch={removeRecentSearch}
              onSelectBrowseCategory={selectBrowseCategory}
              onPlaySingle={(t, l) => playSingle(t, l)}
              onTrackMenu={(t, e) => openTrackMenu(t, e)}
              onNavigateToArtist={navigateToArtist}
              onNavigateToCollection={(id) => navigateTo('collection', id)}
              onToggleLike={(t, e) => toggleLikeTrack(t, e)}
            />
            </ErrorBoundary>

          <!-- VIEW: LIBRARY -->
          {:else if activeNav === 'library'}
            <ErrorBoundary name="Library">
            {#await loadLibraryView()}
              <div role="status" class="p-5 text-sm text-muted-fg">Loading…</div>
            {:then { default: LibraryView }}
            <LibraryView
              {librarySubTab}
              {viewingLocalPlaylist}
              {localPlaylists}
              {favoriteTracks}
              {savedAlbums}
              {savedArtists}
              {downloadedTracks}
              {activeDownloads}
              {currentTrack}
              {isPlaying}
              {shuffleMode}
              {visibleTrackLimit}
              {isYtLoggedIn}
              onOpenYtSync={() => (showYtAccountModal = true)}
              onSetLibrarySubTab={(t) => {
                if (t !== 'all' && librarySubTab === 'all' && !viewingLocalPlaylist) {
                  savedLibraryRootScroll = mainScrollEl?.scrollTop || lastMainScrollTop;
                }
                librarySubTab = t;
                restoreMainScroll(t === 'all' && !viewingLocalPlaylist ? savedLibraryRootScroll : 0);
              }}
              onSelectLocalPlaylist={(pl) => {
                if (pl && !viewingLocalPlaylist && librarySubTab === 'all') {
                  savedLibraryRootScroll = mainScrollEl?.scrollTop || lastMainScrollTop;
                }
                viewingLocalPlaylist = pl;
                restoreMainScroll(!pl && librarySubTab === 'all' ? savedLibraryRootScroll : 0);
              }}
              onOpenCreatePlaylist={openCreatePlaylistDialog}
              onOpenImport={() => (showImportYtModal = true)}
              onDeletePlaylist={(id) => {
                if (isYtLoggedIn) {
                  deletePlaylistFromCloud(id);
                }
                library.deletePlaylist(id);
                refreshLibrary();
              }}
              onRenamePlaylist={(id, newName) => {
                library.renamePlaylist(id, newName);
                invoke('rename_playlist', { playlistId: id, name: newName, description: null }).catch(() => {});
                if (isYtLoggedIn) {
                  const updatedPl = library.get().playlists.find(p => p.id === id);
                  if (updatedPl) syncPlaylistToCloud(updatedPl, 'name');
                }
                refreshLibrary();
              }}
              onReorderPlaylistTrack={(plId, fromIdx, toIdx) => {
                library.reorderPlaylistTrack(plId, fromIdx, toIdx);
                if (isYtLoggedIn) {
                  const updatedPl = library.get().playlists.find(p => p.id === plId);
                  if (updatedPl) syncPlaylistToCloud(updatedPl, 'tracks');
                }
                refreshLibrary();
              }}
              onSelectTrack={(idx, list) => selectTrack(idx, list)}
              onTrackMenu={(t, e, inPlId) => openTrackMenu(t, e, inPlId)}
              onCycleShuffleMode={cycleShuffleMode}
              onTriggerDownload={(t) => triggerDownload(t)}
              onSyncYtPlaylist={async (pl) => {
                if (!isYtLoggedIn) {
                  showYtAccountModal = true;
                  return;
                }
                syncPlaylistToCloud(pl);
                try {
                  await drain();
                } catch (err) {
                  showToast(errorMessage(err, 'sinkronisasi playlist'));
                  return;
                }
                showToast(`Playlist "${pl.name}" disinkronkan ke RMusic Cloud`);
              }}
              onNavigateToSearch={() => navigateTo('search')}
              onNavigateToArtist={navigateToArtist}
              onNavigateToCollection={(id) => navigateTo('collection', id)}
              onToggleLikeTrack={(t, e) => toggleLikeTrack(t, e)}
              onRefreshDownloads={refreshDownloads}
              onOpenDownloadFolder={handleOpenDownloadFolder}
               onPlayDownloadedTrack={(dt) => playDownloadedTrack(dt)}
               onRetryDownload={retryDownload}
              {scannedLocalTracks}
              {isScanningLocal}
              selectedScanFolder={customScanFolder}
              {audioPermDenied}
              onScanLocalMusic={scanLocalMusicFiles}
              onPlayLocalTrack={playLocalTrack}
              onPickScanFolder={handlePickScanFolder}
              onClearScanFolder={() => { customScanFolder = null; scanLocalMusicFiles(); }}
              onOpenPermissionSettings={openAndroidPermissionSettings}
              onOpenDeviceSync={() => (showDeviceSyncModal = true)}
              onTogglePlay={togglePlay}
            />
            {/await}
            </ErrorBoundary>

          <!-- VIEW: DOWNLOADS & OFFLINE VAULT -->
          {:else if activeNav === 'downloads'}
            <ErrorBoundary name="Downloads">
            {#await loadDownloadsView()}
              <div role="status" class="p-5 text-sm text-muted-fg">Loading…</div>
            {:then { default: DownloadsView }}
            <DownloadsView
              {downloadedTracks}
              {activeDownloads}
              {currentTrack}
              {isPlaying}
              {offlineModeOnly}
              {downloadError}
              cacheSizeMb={downloadsCacheMb}
              onRetryDownloads={refreshDownloads}
              onToggleOfflineMode={() => {
                offlineModeOnly = !offlineModeOnly;
                void refreshStreamingPolicy().catch(() => {});
                showToast(offlineModeOnly ? 'Offline Mode Enabled (Data Saver)' : 'Offline Mode Disabled');
              }}
              onPlayOffline={(shuffle) => {
                let trackList: TrackInfo[] = downloadedTracks.map(d => ({
                  id: d.video_id,
                  title: d.title,
                  artist: d.artist,
                  album: d.album,
                  duration_secs: d.duration_secs || 0,
                  thumbnail_url: d.cover_data_url || ''
                }));
                if (shuffle) trackList = shuffleFisherYates(trackList);
                selectTrack(0, trackList);
                showToast(shuffle ? `Shuffling ${trackList.length} offline tracks` : `Playing ${trackList.length} offline tracks`);
              }}
              onPlayDownloadedTrack={(dt) => playDownloadedTrack(dt)}
              onDeleteDownloadedTrack={(videoId) => deleteDownloadedSong(videoId)}
              onRetryDownload={retryDownload}
              onExplore={() => navigateTo('explore')}
              onClearCache={async () => {
                try {
                  await invoke('clear_cache');
                  downloadsCacheMb = 0;
                  showToast('Stream cache cleared!');
                } catch (err) {
                  showToast(errorMessage(err, 'clearing cache'));
                }
              }}
            />
            {/await}
            </ErrorBoundary>

          <!-- VIEW: ARTIST DETAIL -->
          {:else if activeNav === 'artist'}
            <ErrorBoundary name="Artist">
            {#await loadArtistDetailView()}
              <div role="status" class="p-5 text-sm text-muted-fg">Loading…</div>
            {:then { default: ArtistDetailView }}
            <ArtistDetailView
              {artistDetail}
              {currentTrack}
              {isPlaying}
              {downloadedTracks}
              isArtistSaved={artistDetail ? savedArtists.some(a => a.id === artistDetail!.id) : false}
              onSelectTrack={(idx, tList) => selectTrack(idx, tList)}
              onToggleSaveArtist={() => {
                if (!artistDetail) return;
                const targetId = artistDetail.id;
                const wasSaved = savedArtists.some(a => a.id === targetId);
                savedArtists = wasSaved
                  ? savedArtists.filter(a => a.id !== targetId)
                  : [{ id: targetId, name: artistDetail.name, avatar_url: artistDetail.header_image_url, subscriber_count: artistDetail.subscriber_count }, ...savedArtists];
                showToast(!wasSaved ? `Following ${artistDetail.name}` : `Unfollowed ${artistDetail.name}`);
                setTimeout(() => {
                  library.toggleSaveArtist({
                    id: targetId,
                    name: artistDetail!.name,
                    avatar_url: artistDetail!.header_image_url,
                    subscriber_count: artistDetail!.subscriber_count
                  });
                  refreshLibrary();
                  if (isYtLoggedIn) {
                    syncUserStateToCloud({ saved_artists: library.get().saved_artists });
                  }
                }, 0);
              }}
              onStartRadio={(t) => startRadioForTrack(t)}
              onTrackMenu={(t, e) => openTrackMenu(t, e)}
              onArtistClick={(artist, artistId) => navigateToArtist(artist, artistId)}
              onSelectAlbum={(albId) => navigateTo('collection', albId)}
            />
            {/await}
            </ErrorBoundary>

          <!-- VIEW: COLLECTION (ALBUM / PLAYLIST) DETAIL -->
          {:else if activeNav === 'collection'}
            <ErrorBoundary name="Album / Playlist">
            {#await loadCollectionDetailView()}
              <div role="status" class="p-5 text-sm text-muted-fg">Loading…</div>
            {:then { default: CollectionDetailView }}
            <CollectionDetailView
              {collectionDetail}
              {currentTrack}
              {isPlaying}
              {downloadedTracks}
              isAlbumSaved={collectionDetail ? savedAlbums.some(a => a.id === collectionDetail!.id) : false}
              onSelectTrack={(idx, tList) => selectTrack(idx, tList)}
              onToggleSaveAlbum={() => {
                if (!collectionDetail) return;
                const colId = collectionDetail.id;
                const wasSaved = savedAlbums.some(a => a.id === colId);
                savedAlbums = wasSaved
                  ? savedAlbums.filter(a => a.id !== colId)
                  : [{ id: colId, name: collectionDetail.title, artist: collectionDetail.author || 'Various Artists', cover_url: collectionDetail.thumbnail_url, year: collectionDetail.year }, ...savedAlbums];
                showToast(!wasSaved ? 'Album saved to library' : 'Album removed from library');
                setTimeout(() => {
                  library.toggleSaveAlbum({
                    id: colId,
                    name: collectionDetail!.title,
                    artist: collectionDetail!.author || 'Various Artists',
                    cover_url: collectionDetail!.thumbnail_url,
                    year: collectionDetail!.year,
                  });
                  refreshLibrary();
                  if (isYtLoggedIn) {
                    syncUserStateToCloud({ saved_albums: library.get().saved_albums });
                  }
                }, 0);
              }}
              onTrackMenu={(t, e) => openTrackMenu(t, e)}
              onArtistClick={(artist) => navigateToArtist(artist, null)}
              onTriggerDownload={(t) => triggerDownload(t)}
              onDownloadAll={(list) => downloadAllBatch(list)}
              onTogglePlay={togglePlay}
            />
            {/await}
            </ErrorBoundary>
          {/if}
          </div>
          {/key}
        </div>
      </main>

      <!-- RIGHT DRAWER: Live Synced Lyrics & Interactive Queue -->
      {#if showLyricsPanel}
        {#await loadRightDrawer() then { default: RightDrawerComp }}
        <RightDrawerComp
          {showLyricsPanel}
          {rightDrawerTab}
          {lyricsLines}
          {lyricsSynced}
          {positionSecs}
          {lyricPos}
          {lyricsFooter}
          {lyricsLoading}
          {realRecentlyPlayed}
          {currentTrack}
          {tracks}
          {queueIndex}
          isLiked={currentTrack ? favoriteTracks.some(f => f.id === currentTrack!.id) : false}
          onToggleLike={toggleLikeCurrent}
          onAddToPlaylist={(t) => { selectedTrackForModal = t; showAddToPlaylistModal = true; }}
          onSetTab={(t) => (rightDrawerTab = t)}
          onClose={() => (showLyricsPanel = false)}
          onSeek={seek}
          onPlaySingle={(t, l) => playSingle(t, l)}
          onTrackMenu={(t, e) => openTrackMenu(t, e)}
          onPlayNext={(t) => playNext(t)}
          onNavigateToArtist={navigateToArtist}
          onStartRadio={(t, e) => startRadioForTrack(t, e)}
          onClearQueue={clearQueue}
          onSelectTrack={(idx) => selectTrack(idx)}
          onMoveQueueTrack={(from, to) => moveQueueTrack(from, to)}
          onRemoveQueueTrack={(idx) => removeQueueTrack(idx)}
        />
        {/await}
        {/if}
      </div>
    </div>

    <!-- SOFT BOTTOM DOCK GRADIENT SHIELD FOR MOBILE -->
    {#if isCompactViewport && !isKeyboardOpen}
      <div
        class="md:hidden fixed bottom-0 left-0 right-0 bg-gradient-to-t from-black/95 via-black/55 to-transparent pointer-events-none z-20"
        style="height: calc(118px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)));"
      ></div>
    {/if}

    <!-- MOBILE MINI PLAYER CAPSULE & NAVIGATION BAR (Compact viewports only) -->
    {#if isCompactViewport}
      {#if activeRemoteDevice && !isKeyboardOpen && !showMobileNowPlaying}
        <button
          type="button"
          onclick={() => {
            showConnectedDevicesModal = true;
          }}
          class="md:hidden fixed right-3 z-30 inline-flex items-center gap-1.5 px-3 py-1 rounded-full bg-obsidian/95 backdrop-blur-xl border border-emerald-400/35 text-emerald-300 text-[11px] font-semibold shadow-lg cursor-pointer"
          style="bottom: calc({currentTrack ? '128px' : '70px'} + max(8px, var(--safe-bottom, env(safe-area-inset-bottom, 0px))));"
        >
          <span class="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse"></span>
          <span>Memutar di {activeRemoteDevice.deviceName}</span>
        </button>
      {/if}
      <MobileMiniPlayer
        {currentTrack}
        {positionSecs}
        {durationSecs}
        {isPlaying}
        {isBuffering}
        {reservePercent}
        isLiked={currentTrack ? favoriteTracks.some(f => f.id === currentTrack!.id) : false}
        isDownloaded={currentTrack ? downloadedTracks.some(d => d.video_id === currentTrack!.id) : false}
        {isKeyboardOpen}
        onOpenMobileNowPlaying={() => { mobilePlayerSubMode = 'artwork'; showMobileNowPlaying = true; }}
        onPrev={handlePrev}
        onNext={handleNext}
        onTogglePlay={togglePlay}
        onToggleLike={toggleLikeCurrent}
      />

      <MobileNav
        {activeNav}
        {isKeyboardOpen}
        onNavigate={(nav) => {
          if (nav === activeNav && !viewingLocalPlaylist) {
            if (nav === 'library' && librarySubTab !== 'all') {
              librarySubTab = 'all';
            }
            mainScrollEl?.scrollTo({ top: 0, behavior: 'smooth' });
            if (nav === 'search') {
              requestAnimationFrame(() => {
                (document.querySelector('[data-mobile-search]') as HTMLInputElement | null)?.focus();
              });
            }
            return;
          }
          navigateTo(nav as any);
        }}
      />
    {/if}

    <!-- SPOTIFY-STYLE RESPONSIVE 3-COLUMN PLAYER BAR: Centered Floating Island Dock -->
    {#if activeRemoteDevice && !showZenPlayer && !isCompactViewport}
      <div class="hidden md:flex fixed bottom-[94px] right-6 z-[45]">
        <button
          type="button"
          onclick={() => {
            showConnectedDevicesModal = true;
          }}
          class="inline-flex items-center gap-2 px-3.5 py-1.5 rounded-full bg-obsidian/95 backdrop-blur-xl border border-emerald-400/35 text-emerald-300 text-[11px] font-semibold hover:bg-emerald-500/20 transition shadow-xl cursor-pointer"
        >
          <span class="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse"></span>
          <span>Memutar di {activeRemoteDevice.deviceName}</span>
        </button>
      </div>
    {/if}
    {#if !showZenPlayer && !isCompactViewport}
      <PlayerBar
        {currentTrack}
        {isPlaying}
        {isBuffering}
        {reservePercent}
        bind:positionSecs
        bind:isScrubbing
        {durationSecs}
        {volume}
        isLiked={currentTrack ? favoriteTracks.some(f => f.id === currentTrack!.id) : false}
        {downloadedTracks}
        {activeDownloads}
        {shuffleMode}
        {repeatMode}
        {showLyricsPanel}
        {rightDrawerTab}
        {sleepTimerMinutes}
        {isDspActive}
        onOpenZenPlayer={() => (showZenPlayer = true)}
        onNavigateToArtist={navigateToArtist}
        onToggleLike={toggleLikeCurrent}
        onTriggerDownload={(t, e) => triggerDownload(t)}
        onCycleShuffleMode={cycleShuffleMode}
        onPrev={handlePrev}
        onTogglePlay={togglePlay}
        onNext={handleNext}
        onCycleRepeat={cycleRepeat}
        onSeek={seek}
        onVolumeChange={setVolume}
        onToggleNowPlayingDrawer={toggleNowPlayingDrawer}
        onToggleLyricsDrawer={toggleLyricsDrawer}
        onToggleQueueDrawer={toggleQueueDrawer}
        isCloudLoggedIn={isYtLoggedIn}
        {connectStatus}
        myDevice={myConnectDevice}
        {connectDevices}
        {remoteTargetDeviceId}
        onSelectRemoteDevice={selectRemoteDevice}
        onSelectLocalDevice={selectLocalDevice}
        onOpenCloudLogin={() => (showYtAccountModal = true)}
        onOpenAudioFx={() => (showAudioFxModal = true)}
        onOpenSleepTimer={() => (showSleepTimerModal = true)}
      />
    {/if}
  </div>

  <!-- FULLSCREEN / SPLIT PLAYER & SYNCED LYRICS (Ref 2) -->
  {#if driving}
    <div class="fixed inset-0 z-[200] bg-black text-white flex flex-col items-center justify-evenly p-6 gap-4" role="dialog" aria-label="Car mode" aria-modal="true">
      <button class="rounded-full px-6 py-4 bg-white/10" onclick={() => driving = false}>Exit car mode</button>
      <div class="text-center max-w-full"><h2 class="line-clamp-2 text-3xl font-bold">{currentTrack?.title || 'RMusic'}</h2>
        <p class="text-xl mt-3 text-white/65 truncate">{currentTrack?.artist || 'Ready'}</p></div>
      <div class="flex gap-4 items-center">
        <button class="p-5 bg-white/10 rounded-full" aria-label="Previous" onclick={handlePrev}><Icon name="skip-back" size={32}/></button>
        <button class="p-6 bg-white text-black rounded-full" aria-label={isPlaying ? 'Pause' : 'Play'} onclick={togglePlay}><Icon name={isPlaying ? 'pause' : 'play'} size={40}/></button>
        <button class="p-5 bg-white/10 rounded-full" aria-label="Next" onclick={handleNext}><Icon name="skip-forward" size={32}/></button>
      </div>
    </div>
  {/if}

  {#if showZenPlayer && currentTrack}
    {#await loadZenPlayerView() then { default: ZenPlayerViewComp }}
      <ZenPlayerViewComp
        keyboardEnabled={!inputOverlayOpen()}
        {currentTrack}
        {currentStream}
        {isPlaying}
        {isBuffering}
        {reservePercent}
        {positionSecs}
        {lyricPos}
        {durationSecs}
        isLiked={favoriteTracks.some(f => f.id === currentTrack!.id)}
        isShuffled={shuffleMode !== 'off'}
        repeatMode={repeatMode as any}
        {lyrics}
        {volume}
        onTogglePlay={togglePlay}
        onPrev={handlePrev}
        onNext={handleNext}
        onSeek={seek}
        onToggleLike={toggleLikeCurrent}
        onToggleShuffle={cycleShuffleMode}
        onCycleRepeat={cycleRepeat}
        onVolumeChange={(e: any) => setVolume(Number(e.target?.value ?? volume))}
        onOpenAudioFx={() => (showAudioFxModal = true)}
        onOpenStats={() => (showStatsModal = true)}
        onClose={() => (showZenPlayer = false)}
      />
    {/await}
  {/if}

  <!-- CREATE PLAYLIST DIALOG (Reliable & Intuitive) -->
  {#if showCreatePlaylistModal}
    <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/80 backdrop-blur-md p-4 animate-fade-in">
      <div class="w-full max-w-sm rounded-3xl border border-white/[0.08] bg-modal p-6 shadow-2xl space-y-4">
        <div class="flex items-center justify-between">
          <h3 class="text-base font-bold text-white flex items-center gap-2">
            <svg class="h-4 w-4 text-white" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
              <path stroke-linecap="round" stroke-linejoin="round" d="M12 4v16m8-8H4" />
            </svg>
            Create Playlist
          </h3>
          <button type="button" onclick={() => (showCreatePlaylistModal = false)} class="text-white/40 hover:text-white text-xs"><Icon name="x" size={13} /></button>
        </div>

        <p class="text-xs text-white/50">Enter a name for your new playlist:</p>

        <input
          type="text"
          bind:value={createPlaylistInput}
          onkeydown={(e) => e.key === 'Enter' && confirmCreatePlaylist()}
          placeholder="Playlist name..."
          class="w-full rounded-xl border border-white/10 bg-white/5 px-3.5 py-2 text-sm text-white placeholder-white/30 outline-none focus:border-white/30"
        />

        <div class="flex justify-end gap-2.5 pt-2">
          <button
            type="button"
            onclick={() => (showCreatePlaylistModal = false)}
            class="rounded-full bg-white/[0.06] px-4 py-2 text-xs font-semibold text-white/70 hover:bg-white/[0.12] hover:text-white"
          >
            Cancel
          </button>
          <button
            type="button"
            onclick={() => confirmCreatePlaylist()}
            class="rounded-full bg-white px-4 py-2 text-xs font-semibold text-black hover:bg-white/85 transition-colors"
          >
            Create Playlist
          </button>
        </div>
      </div>
    </div>
  {/if}

  <!-- ADD TO PLAYLIST PICKER MODAL -->
  {#if showAddToPlaylistModal && selectedTrackForModal}
    <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/80 backdrop-blur-md p-4 animate-fade-in">
      <div class="w-full max-w-sm rounded-3xl border border-white/[0.08] bg-modal p-6 shadow-2xl space-y-4">
        <div class="flex items-center justify-between">
          <h3 class="text-base font-bold text-white">Add to Playlist</h3>
          <button type="button" onclick={() => (showAddToPlaylistModal = false)} class="text-white/40 hover:text-white text-xs"><Icon name="x" size={13} /></button>
        </div>
        <p class="text-xs text-white/50 truncate">Choose playlist for "{selectedTrackForModal.title}":</p>

        <!-- Inline New Playlist Creator inside Modal -->
        <div class="flex gap-2 pt-1">
          <input
            type="text"
            bind:value={modalNewPlaylistName}
            onkeydown={(e) => e.key === 'Enter' && createAndAddTrackToPlaylist()}
            placeholder="New playlist name..."
            class="flex-1 rounded-xl border border-white/10 bg-white/5 px-3.5 py-2 text-xs text-white placeholder-white/30 outline-none focus:border-white/30"
          />
          <button
            type="button"
            onclick={() => createAndAddTrackToPlaylist()}
            class="rounded-full bg-white px-4 py-2 text-xs font-semibold text-black hover:bg-white/85 transition-colors"
          >
            + Create
          </button>
        </div>

        <div class="space-y-1.5 max-h-56 overflow-y-auto no-scrollbar pt-2 border-t border-white/[0.06]">
          {#each localPlaylists as pl (pl.id)}
            <button
              type="button"
              onclick={() => addTrackToPlaylist(pl.id)}
              class="flex w-full items-center justify-between rounded-xl bg-white/5 px-4 py-2.5 text-left text-xs font-medium text-white hover:bg-white/10 transition-[background-color,color,transform,opacity,width,height]"
            >
              <span class="truncate">{pl.name}</span>
              <span class="text-xs text-white/40 font-mono">{pl.tracks.length} tracks</span>
            </button>
          {/each}
        </div>
      </div>
    </div>
  {/if}

  <!-- MOBILE NOW PLAYING SHEET (RMusic Immersion Sheet) -->
  {#if showMobileNowPlaying && currentTrack}
    {#await loadMobileNowPlayingSheet() then { default: MobileNowPlayingSheetComp }}
    <MobileNowPlayingSheetComp
      {currentTrack}
      {currentStream}
      {isPlaying}
      {isBuffering}
      {reservePercent}
      {positionSecs}
      {lyricPos}
      {durationSecs}
      {volume}
      isLiked={favoriteTracks.some(f => f.id === currentTrack!.id)}
      isDownloaded={downloadedTracks.some(d => d.video_id === currentTrack!.id)}
      isShuffled={shuffleMode !== 'off'}
      {shuffleMode}
      repeatMode={repeatMode as any}
      radioMode={isInfinity}
      queue={tracks}
      {queueIndex}
      {lyrics}
      {lyricsLoading}
      bind:activeMode={mobilePlayerSubMode}
      onTogglePlay={togglePlay}
      onPrev={handlePrev}
      onNext={handleNext}
      onSeek={seek}
      onChangeVolume={(v) => setVolume(v)}
      onToggleLike={toggleLikeCurrent}
      onToggleShuffle={cycleShuffleMode}
      onCycleRepeat={cycleRepeat}
      onToggleRadio={() => (isInfinity = !isInfinity)}
      onDownload={(t) => triggerDownload(t)}
      onOpenActions={(t) => { mobileActionTrack = t; }}
      onGoToArtist={(artist, artistId) => { showMobileNowPlaying = false; navigateToArtist(artist, artistId); }}
      onGoToAlbum={(album, albumId) => { showMobileNowPlaying = false; if (albumId) navigateTo('collection', albumId); }}
      onPlayQueueTrack={(idx) => selectTrack(idx)}
      onMoveQueueTrack={(from, to) => moveQueueTrack(from, to)}
      onRemoveQueueTrack={(idx) => removeQueueTrack(idx)}
      onOpenAudioFx={() => (showAudioFxModal = true)}
      {sleepTimerMinutes}
      {isDspActive}
      {remoteTargetDeviceId}
      onOpenDevices={() => (showConnectedDevicesModal = true)}
      onClose={() => (showMobileNowPlaying = false)}
    />
    {/await}
  {/if}

  <!-- MOBILE TRACK ACTION SHEET (3-DOTS MENU) -->
  {#if mobileActionTrack}
    {#await loadMobileBottomSheet() then { default: MobileBottomSheetComp }}
    <MobileBottomSheetComp
      track={mobileActionTrack}
      hidden={tasteProfile.isHidden(mobileActionTrack.id)}
      onRecommendation={toggleRecommendation}
      isLiked={favoriteTracks.some(f => f.id === mobileActionTrack!.id)}
      isDownloaded={downloadedTracks.some(d => d.video_id === mobileActionTrack!.id)}
      playlists={localPlaylists}
      onPlayNext={(t) => playNext(t)}
      onAddToQueue={(t) => addToQueue(t)}
      onStartRadio={(t) => startRadioForTrack(t)}
      onToggleLike={(t) => toggleLikeTrack(t)}
      onDownload={(t) => triggerDownload(t)}
      onDeleteDownload={(t) => deleteDownloadedSong(t.id)}
      onAddToPlaylist={(plId, t) => { selectedTrackForModal = t; addTrackToPlaylist(plId); }}
      onCreatePlaylistWithTrack={(t) => { selectedTrackForModal = t; modalNewPlaylistName = `${t.title} Mix`; createAndAddTrackToPlaylist(); }}
      onGoToArtist={(artist, artistId) => { mobileActionTrack = null; navigateToArtist(artist, artistId); }}
      onGoToAlbum={(_album, albumId) => { mobileActionTrack = null; if (albumId) navigateTo('collection', albumId); }}
      onCopyLink={(t) => {
        navigator.clipboard?.writeText(`https://music.youtube.com/watch?v=${t.id}`);
        showToast('Link copied to clipboard!');
      }}
      onSetSleepTimer={(minutes) => setSleepTimer(minutes)}
      positionSecs={positionSecs}
      showToast={showToast}
      onClose={() => (mobileActionTrack = null)}
    />
    {/await}
  {/if}

  <!-- GLOBAL CONTEXT MENU -->
  {#if activeMenuTrack}
    <ContextMenu
      track={activeMenuTrack}
      hidden={tasteProfile.isHidden(activeMenuTrack.id)}
      onRecommendation={toggleRecommendation}
      x={menuPos.x}
      y={menuPos.y}
      isLiked={favoriteTracks.some(f => f.id === activeMenuTrack!.id)}
      isDownloaded={downloadedTracks.some(d => d.video_id === activeMenuTrack!.id)}
      playlists={localPlaylists}
      onPlayNext={(t) => playNext(t)}
      onAddToQueue={(t) => addToQueue(t)}
      onStartRadio={(t) => startRadioForTrack(t)}
      onToggleLike={(t) => toggleLikeTrack(t)}
      onDownload={(t) => triggerDownload(t)}
      onDeleteDownload={(t) => deleteDownloadedSong(t.id)}
      onAddToPlaylist={(plId, t) => { selectedTrackForModal = t; addTrackToPlaylist(plId); }}
      onCreatePlaylistWithTrack={(t) => { selectedTrackForModal = t; modalNewPlaylistName = `${t.title} Mix`; createAndAddTrackToPlaylist(); }}
      onGoToArtist={(artist, artistId) => { closeTrackMenu(); navigateToArtist(artist, artistId); }}
      onGoToAlbum={(_album, _albumId) => { if (activeMenuTrack) { navigateToAlbumOrTrack(activeMenuTrack); closeTrackMenu(); } }}
      onCopyLink={(t) => {
        navigator.clipboard?.writeText(`https://music.youtube.com/watch?v=${t.id}`);
        showToast('YouTube link copied to clipboard!');
      }}
      onClose={closeTrackMenu}
      positionSecs={positionSecs}
      showToast={showToast}
    />
  {/if}

  <!-- SETTINGS MODAL -->
  {#if showSettingsModal}
    {#await loadSettingsModal()}
      <div class="fixed inset-0 z-[60] bg-black/80 flex items-center justify-center">
        <div class="h-7 w-7 animate-spin rounded-full border-2 border-white border-t-transparent"></div>
      </div>
    {:then { default: SettingsModalComp }}
      <SettingsModalComp
          foundUpdate={updateInfo}
          {checkingUpdate}
          {updateBusy}
          {updateStatus}
          onCheckUpdate={() => refreshUpdate(true)}
          onApplyUpdate={applyUpdate}
          bind:mobileSubPage={settingsSubPage}
          settings={appSettings}
          onUpdateSettings={handleUpdateSettings}
          flushSettings={() => settingsWrites}
          onClose={() => {
            showSettingsModal = false;
            settingsSubPage = null;
          }}
          onOpenDownloadsManager={() => {
            showSettingsModal = false;
            settingsSubPage = null;
            openDownloads();
          }}
          onShowToast={showToast}
          onOpenYtSync={() => (showYtAccountModal = true)}
          onOpenListenTogether={() => (showListenTogetherModal = true)}
          onOpenAudioFx={() => {
            showSettingsModal = false;
            settingsSubPage = null;
            showAudioFxModal = true;
          }}
          onOpenConnectedDevices={() => {
            showSettingsModal = false;
            settingsSubPage = null;
            showConnectedDevicesModal = true;
          }}
          onOpenLocalScanner={() => {
            activeNav = 'library';
            librarySubTab = 'local_music';
            showSettingsModal = false;
            settingsSubPage = null;
            if (!scannedLocalTracks.length) scanLocalMusicFiles();
          }}
          {isYtLoggedIn}
          {ytAccountInfo}
          {userDisplayName}
          onUpdateDisplayName={(name) => updateDisplayName(name)}
      />
    {/await}
  {/if}

  <!-- LISTEN TOGETHER PARTY MODAL -->
  {#if showListenTogetherModal || listenTogetherActivated}
    {#await loadListenTogetherModal() then { default: ListenTogetherModalComp }}
      <ListenTogetherModalComp
        isOpen={showListenTogetherModal}
        {currentTrack}
        {isPlaying}
        currentTime={positionSecs}
        {userDisplayName}
        onClose={() => (showListenTogetherModal = false)}
        onSyncTrack={handleSyncPartyTrack}
        onShowToast={showToast}
      />
    {/await}
  {/if}

  <!-- DEVICE SYNC MODAL (PC & ANDROID LIBRARY SYNC) -->
  {#if showDeviceSyncModal}
    {#await loadDeviceSyncModal() then { default: DeviceSyncModalComp }}
      <DeviceSyncModalComp
        isOpen={showDeviceSyncModal}
        favoriteTracks={library.get().liked_tracks}
        localPlaylists={library.get().playlists}
        onClose={() => (showDeviceSyncModal = false)}
        onApplySyncedData={(data) => {
          const merged = library.mergeSyncedData(data);
          for (const t of data.favorite_tracks ?? []) syncLikeToCloud(t, true);
          for (const p of data.local_playlists ?? []) {
            const updated = merged.playlists.find(item => item.id === p.id);
            if (updated) syncPlaylistToCloud(updated);
          }
          refreshLibrary();
        }}
        onShowToast={showToast}
      />
    {/await}
  {/if}

  <!-- IMPORT SPOTIFY & YOUTUBE PLAYLIST MODAL -->
  <ImportPlaylistModal
    isOpen={showImportYtModal}
    onImport={(url) => importYouTubePlaylist(url)}
    onClose={() => (showImportYtModal = false)}
  />

  <!-- RMUSIC CLOUD ACCOUNT SYNC MODAL -->
  {#if showYtAccountModal}
    {#await loadCloudAccountModal() then { default: CloudAccountModalComp }}
      <CloudAccountModalComp
        onClose={() => (showYtAccountModal = false)}
        onShowToast={showToast}
        onSyncComplete={(cloudState) => {
          applyCloudSettings(cloudState?.settings);
          refreshLibrary();
        }}
      />
    {/await}
  {/if}

  <!-- LISTENING STATS & ACTIVITY LOG MODAL -->
  {#if showStatsModal}
    {#await loadListeningStatsModal() then { default: ListeningStatsModalComp }}
      <ListeningStatsModalComp
        {sessionMetrics}
        {personalizationPaused}
        {hiddenCount}
        onTogglePersonalization={togglePersonalization}
        onResetHidden={() => { tasteProfile.resetHidden(); tasteVersion++; }}
        recentTracks={realRecentlyPlayed}
        likedTracks={favoriteTracks}
        playlists={localPlaylists as any}
        downloadedCount={downloadedTracks.length}
        {allTimeTopTracks}
        {totalLifetimePlays}
        {userDisplayName}
        stream={currentStream}
        onClose={() => (showStatsModal = false)}
        onPlayTrack={(t) => {
          showStatsModal = false;
          playSingle(t, realRecentlyPlayed);
        }}
      />
    {/await}
  {/if}

  <!-- FIRST-LAUNCH WELCOME ONBOARDING MODAL -->
  {#if showOnboarding}
    {#await loadOnboardingModal() then { default: OnboardingModalComp }}
      <OnboardingModalComp
        onComplete={(openYt, displayName) => {
          showOnboarding = false;
          updateDisplayName(displayName);
          if (displayName.trim()) {
            showToast(`Welcome, ${displayName.trim()}!`);
          }
          if (openYt) {
            showYtAccountModal = true;
          }
        }}
      />
    {/await}
  {/if}

  <!-- AUDIO FX & DSP EQUALIZER MODAL -->
  {#if showAudioFxModal}
    {#await loadAudioFxModal()}
      <div class="fixed inset-0 z-[70] bg-black/80 flex items-center justify-center">
        <div class="h-7 w-7 animate-spin rounded-full border-2 border-white border-t-transparent"></div>
      </div>
    {:then { default: AudioFxModalComp }}
      <AudioFxModalComp
        onClose={() => (showAudioFxModal = false)}
        onShowToast={showToast}
        onOpenDevices={() => {
          showAudioFxModal = false;
          showConnectedDevicesModal = true;
        }}
        onOpenSleepTimer={() => {
          showAudioFxModal = false;
          showSleepTimerModal = true;
        }}
        {sleepTimerMinutes}
        crossfadeSeconds={appSettings.crossfade_seconds || 0}
        onCrossfadeChange={handleCrossfadeChange}
        normalizeEnabled={appSettings.audio_normalization || false}
        onNormalizeChange={handleNormalizeChange}
        {currentTrack}
        {currentStream}
        onEqActiveChange={(active) => (isDspActive = active)}
      />
    {/await}
  {/if}

  <!-- CONNECTED AUDIO DEVICES MODAL (RMusic Connect + Local Outputs) -->
  {#if showConnectedDevicesModal}
    {#await loadConnectedDevicesModal() then { default: ConnectedDevicesModalComp }}
      <ConnectedDevicesModalComp
        onEqChange={active => isDspActive = active}
        onClose={() => (showConnectedDevicesModal = false)}
        onShowToast={showToast}
        isCloudLoggedIn={isYtLoggedIn}
        {connectStatus}
        myDevice={myConnectDevice}
        {connectDevices}
        {remoteTargetDeviceId}
        onRefreshConnect={() => (connectStatus === 'connected' ? requestDeviceDiscovery() : reconnectRealtime())}
        onSelectRemoteDevice={selectRemoteDevice}
        onSelectLocalDevice={selectLocalDevice}
        onOpenCloudLogin={() => (showYtAccountModal = true)}
      />
    {/await}
  {/if}

  <!-- SLEEP TIMER MODAL -->
  <SleepTimerModal
    isOpen={showSleepTimerModal}
    {sleepTimerMinutes}
    {sleepTimerRemainingSecs}
    onSetTimer={(m) => setSleepTimer(m)}
    onClose={() => (showSleepTimerModal = false)}
  />

  <!-- COMMAND PALETTE (Ctrl+K) -->
  <CommandPalette
    open={showCommandPalette}
    playlists={localPlaylists}
    onSelectPlaylist={(pl) => openLocalPlaylist(pl)}
    onSearchCatalog={(q) => executeSearch(q)}
    onNavigate={(nav) => navigateTo(nav as any)}
    onToggleLyrics={toggleLyricsDrawer}
    onToggleQueue={toggleQueueDrawer}
    onOpenZen={() => { if (currentTrack) showZenPlayer = true; else showToast('Play a track first'); }}
    onOpenAudioFx={() => (showAudioFxModal = true)}
    onOpenSettings={() => { settingsSubPage = null; showSettingsModal = true; }}
    onOpenListenTogether={() => (showListenTogetherModal = true)}
    onOpenCreatePlaylist={openCreatePlaylistDialog}
    onClose={() => (showCommandPalette = false)}
  />

  <!-- DESKTOP KEYBOARD SHORTCUTS OVERLAY (?) -->
  {#if showShortcutsModal}
    <div
      class="fixed inset-0 z-[75] flex items-center justify-center bg-black/60 backdrop-blur-sm p-4 animate-backdrop-fade"
      role="dialog"
      aria-modal="true"
      aria-label="Keyboard shortcuts"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) showShortcutsModal = false; }}
      onkeydown={(e) => { if (e.key === 'Escape') showShortcutsModal = false; }}
    >
      <div class="w-full max-w-sm max-h-[85dvh] overflow-y-auto rounded-2xl bg-dock/92 backdrop-blur-3xl ring-1 ring-white/[0.12] p-5 shadow-2xl space-y-4 animate-menu-open">
        <div class="flex items-center justify-between">
          <h3 class="text-sm font-bold text-white tracking-tight">Keyboard Shortcuts</h3>
          <button
            type="button"
            onclick={() => (showShortcutsModal = false)}
            class="h-7 w-7 rounded-full bg-white/[0.08] hover:bg-white/[0.14] flex items-center justify-center text-white/75 hover:text-white transition-colors"
          >
            <Icon name="x" size={14} />
          </button>
        </div>
        <div class="space-y-2 text-xs">
          {#each [
            ['Command Palette', isMac ? '⌘ K' : 'Ctrl + K'],
            ...(isMac ? [
              ['Search', '⌘ F'], ['Settings', '⌘ ,'], ['Back / Forward', '⌘ [ / ⌘ ]'],
              ['Previous / Next', '⌘ ← / ⌘ →'], ['Volume', '⌘ ↑ / ⌘ ↓'],
              ['Browse history', 'Swipe on page'], ['Change track', 'Swipe on player'],
              ['Adjust volume', 'Scroll on volume']
            ] : []),
            ['Play / Pause', 'Space'],
            ['Next / Previous', 'N / P'],
            ['Seek ±5s', '← / →'],
            ['Volume', '↑ / ↓'],
            ['Mute', 'M'],
            ['Full Screen', 'F'],
            ['Lyrics / Queue', 'L / Q']
          ] as [label, keyHint]}
            <div class="flex items-center justify-between py-1">
              <span class="text-white/75">{label}</span>
              <kbd class="px-2 py-0.5 rounded-md bg-white/[0.08] font-mono text-[11px] text-white">{keyHint}</kbd>
            </div>
          {/each}
        </div>
      </div>
    </div>
  {/if}

  <!-- UPDATE AVAILABLE PROMPT -->
  {#if updateInfo && !showSettingsModal}
    <div class="fixed top-[calc(var(--safe-top,0px)+1rem)] left-1/2 -translate-x-1/2 z-[60] flex items-center gap-3 rounded-full bg-[#18181b]/95 ring-1 ring-white/[0.14] px-4 py-2 text-xs font-semibold text-white shadow-2xl animate-menu-open max-w-[calc(100vw-2rem)]">
      <span class="truncate">{updateStatus || ('RMusic v' + updateInfo.version + ' tersedia')}{updateBusy ? ' — memproses…' : ''}</span>
      {#if !updateBusy}
        <button type="button" onclick={applyUpdate} class="px-2.5 py-0.5 rounded-full bg-white text-black text-[11px] font-bold shrink-0 disabled:opacity-60">{updateInfo.installed?.() ? 'Buka ulang' : 'Update'}</button>
        <button type="button" aria-label="Tutup" onclick={async () => { const u = updateInfo; updateInfo = null; updateStatus = ''; await u?.close().catch(() => {}); }} class="px-2 py-0.5 rounded-full bg-white/12 text-white text-[11px] font-bold shrink-0"><Icon name="x" size={13} /></button>
      {/if}
    </div>
  {/if}

  <!-- HANDOFF PROMPT -->
  {#if handoffPrompt}
    <div class="fixed top-[calc(var(--safe-top,0px)+1rem)] left-1/2 -translate-x-1/2 z-[60] flex items-center gap-3 rounded-full bg-[#18181b]/95 ring-1 ring-white/[0.14] px-4 py-2 text-xs font-semibold text-white shadow-2xl animate-menu-open max-w-[calc(100vw-2rem)]">
      <span class="truncate">Continue "{handoffPrompt.title}" from your other device?</span>
      <button type="button" onclick={acceptHandoffPlay} class="px-2.5 py-0.5 rounded-full bg-white text-black text-[11px] font-bold shrink-0">Play here</button>
      <button type="button" onclick={() => { handoffPrompt = null; if (handoffTimeout) clearTimeout(handoffTimeout); }} class="px-2 py-0.5 rounded-full bg-white/12 text-white text-[11px] font-bold shrink-0"><Icon name="x" size={13} /></button>
    </div>
  {/if}

  <!-- TOAST NOTIFICATION -->
  {#if toastNotification}
    <div class="fixed {currentTrack && !isKeyboardOpen ? 'bottom-[calc(126px_+_max(8px,var(--safe-bottom,env(safe-area-inset-bottom,0px))))]' : 'bottom-[calc(68px_+_max(8px,var(--safe-bottom,env(safe-area-inset-bottom,0px))))]'} left-1/2 -translate-x-1/2 md:translate-x-0 md:left-auto md:bottom-24 md:right-8 z-[140] flex items-center gap-2.5 rounded-full bg-[#18181b]/95 backdrop-blur-2xl ring-1 ring-white/[0.14] px-4 md:px-5 py-2 md:py-2.5 text-xs md:text-sm font-semibold text-white shadow-2xl max-w-[calc(100vw-2rem)] animate-menu-open">
      <span class="h-1.5 w-1.5 rounded-full shrink-0" style="background-color: var(--accent-primary, #ffffff);"></span>
      <span class="truncate">{toastNotification}</span>
      {#if lastRemovedQueueItem}
        <button
          type="button"
          onclick={undoRemoveQueueTrack}
          class="shrink-0 ml-1 px-2.5 py-0.5 rounded-full bg-white/12 hover:bg-white/20 text-white text-[11px] font-bold transition-colors"
        >Undo</button>
      {/if}
    </div>
  {/if}
</div>
