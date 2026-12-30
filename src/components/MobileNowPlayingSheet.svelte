<script lang="ts">
  import TimedLyric from "./TimedLyric.svelte";
  import { onDestroy } from 'svelte';
  import PlayerCover from './PlayerCover.svelte';
  import ReserveIcon from "./ReserveIcon.svelte";
  import type { TrackInfo, TrackLyrics, ResolvedStream } from '../types';
  import Icon from './Icon.svelte';
  import { getTrackAudioInfo, getHighResCoverUrl } from '../utils/audioInfo';
  import {
    isTranslationEnabled,
    setTranslationEnabled,
    subscribeTranslation,
    toggleTranslation,
    getTranslationLang,
    setTranslationLang,
    subscribeTranslationLang,
    hasCjkOrKana,
    getOrFetchTranslation,
    getOrFetchRomanization,
    isRomanizeEnabled,
    toggleRomanize,
    getLyricsOffset,
    subscribeLyricsOffset,
    findActiveLyricIndex,
    type TranslationLang
  } from '../lib/lyricsTranslate';

  interface Props {
    currentTrack: TrackInfo | null;
    currentStream?: ResolvedStream | null;
    isPlaying: boolean;
    isBuffering: boolean;
    reservePercent?: number;
    positionSecs: number;
    lyricPos?: number;
    durationSecs: number;
    volume?: number;
    isLiked: boolean;
    isDownloaded: boolean;
    isShuffled: boolean;
    shuffleMode?: 'off' | 'smart' | 'enhanced';
    repeatMode: 'off' | 'all' | 'one';
    radioMode: boolean;
    queue: TrackInfo[];
    queueIndex: number;
    lyrics: TrackLyrics | null;
    lyricsLoading?: boolean;
    sleepTimerRemainingSecs?: number | null;
    onTogglePlay: () => void;
    onPrev: () => void;
    onNext: () => void;
    onSeek: (seconds: number) => void;
    onChangeVolume?: (vol: number) => void;
    onToggleLike: () => void;
    onToggleShuffle: () => void;
    onCycleRepeat: () => void;
    onToggleRadio: () => void;
    onDownload: (t: TrackInfo) => void;
    onOpenActions: (t: TrackInfo) => void;
    onGoToArtist: (artist: string, artistId?: string | null) => void;
    onGoToAlbum: (album: string, albumId?: string | null) => void;
    onPlayQueueTrack: (index: number) => void;
    onMoveQueueTrack?: (from: number, to: number) => void;
    onRemoveQueueTrack?: (index: number) => void;
    onSetSleepTimer?: (minutes: number) => void;
    onOpenSleepTimer?: () => void;
    sleepTimerMinutes?: number | null;
    onOpenAudioFx?: () => void;
    isDspActive?: boolean;
    remoteTargetDeviceId?: string | null;
    onOpenDevices?: () => void;
    activeMode?: 'artwork' | 'lyrics' | 'queue';
    onClose: () => void;
  }

  let {
    currentTrack,
    currentStream = null,
    isPlaying,
    isBuffering,
    reservePercent = 0,
    positionSecs,
    lyricPos = positionSecs,
    durationSecs,
    volume = 0.85,
    isLiked,
    isDownloaded,
    isShuffled,
    shuffleMode = 'off',
    repeatMode,
    radioMode,
    queue,
    queueIndex,
    lyrics: suppliedLyrics,
    lyricsLoading = false,
    sleepTimerRemainingSecs = null,
    sleepTimerMinutes = null,
    isDspActive = false,
    remoteTargetDeviceId = null,
    onOpenDevices,
    activeMode = $bindable<'artwork' | 'lyrics' | 'queue'>('artwork'),
    onTogglePlay,
    onPrev,
    onNext,
    onSeek,
    onChangeVolume,
    onToggleLike,
    onToggleShuffle,
    onCycleRepeat,
    onToggleRadio,
    onDownload,
    onOpenActions,
    onGoToArtist,
    onGoToAlbum,
    onPlayQueueTrack,
    onMoveQueueTrack,
    onRemoveQueueTrack,
    onSetSleepTimer,
    onOpenSleepTimer,
    onOpenAudioFx,
    onClose
  }: Props = $props();

  let isDraggingScrubber = $state(false);
  let dragSeekValue = $state(0);
  let lyricsContainerEl = $state<HTMLElement | null>(null);
  let lyrics = $derived(suppliedLyrics?.video_id === currentTrack?.id ? suppliedLyrics : null);
  let audioInfo = $derived(getTrackAudioInfo(currentTrack, currentStream));

  let isDraggingSheet = $state(false);
  let isClosing = $state(false);
  let entering = $state(true);
  let closeTimer: ReturnType<typeof setTimeout>;
  let headerDrag = false;
  let lyricPull = false;
  let touchStartY = 0;
  let touchStartX = 0;
  let currentTranslateY = $state(0);

  let draggedQueueIdx = $state(-1);

  function requestClose() {
    if (isClosing) return;
    isClosing = true;
    isDraggingSheet = false;
    closeTimer = setTimeout(() => {
      activeMode = 'artwork';
      onClose();
    }, 250);
  }

  function handleHeaderTouchStart(e: TouchEvent) {
    if (isClosing || e.touches.length !== 1) return;
    entering = false;
    headerDrag = true;
    touchStartY = e.touches[0].clientY;
    touchStartX = e.touches[0].clientX;
    currentTranslateY = 0;
  }

  function handleTouchMove(e: TouchEvent) {
    if (!headerDrag || !e.touches.length) return;
    const diffY = e.touches[0].clientY - touchStartY;
    const diffX = Math.abs(e.touches[0].clientX - touchStartX);
    if (diffY > 6 && diffY > diffX) {
      isDraggingSheet = true;
      currentTranslateY = diffY;
    } else {
      currentTranslateY = 0;
    }
  }

  // Reserve downward pulls at the top for collapse. Leave ordinary scrolling native.
  $effect(() => {
    const list = lyricsContainerEl;
    if (!list) return;
    const interceptPull = (event: TouchEvent) => {
      if (!lyricPull || !event.cancelable || event.touches.length !== 1) return;
      const touch = event.touches[0];
      const dy = touch.clientY - touchStartY;
      if (dy < -4 || list.scrollTop > 1) {
        cancelDrag();
        return;
      }
      if (dy > Math.abs(touch.clientX - touchStartX)) event.preventDefault();
    };
    list.addEventListener('touchmove', interceptPull, { passive: false });
    return () => {
      list.removeEventListener('touchmove', interceptPull);
      cancelDrag();
    };
  });

  function cancelDrag() {
    headerDrag = false;
    lyricPull = false;
    isDraggingSheet = false;
    currentTranslateY = 0;
    artDragX = 0;
    dragAxis = 'none';
  }

  function handleTouchEnd(event: TouchEvent) {
    if (!headerDrag) return;
    const end = event.changedTouches[0];
    const dy = end ? end.clientY - touchStartY : currentTranslateY;
    const dx = end ? Math.abs(end.clientX - touchStartX) : 0;
    const minimize = dy >= 64 && dy > dx * 1.25;
    const fromLyrics = lyricPull;
    cancelDrag();
    if (minimize) {
      if (fromLyrics) activeMode = 'artwork';
      else requestClose();
    }
  }

  let artStartX = 0;
  let artStartY = 0;
  let dragAxis: 'none' | 'x' | 'y' = 'none';
  let artDragX = $state(0);
  let lastArtTapMs = 0;
  let lastTouchEndMs = 0;
  let showLikeFlash = $state(false);
  let likeFlashFilled = $state(true);
  let likeFlashTimer: ReturnType<typeof setTimeout> | undefined;

  function triggerDoubleTapLike() {
    likeFlashFilled = !isLiked;
    onToggleLike();
    if (typeof navigator !== 'undefined' && 'vibrate' in navigator) {
      try { navigator.vibrate(15); } catch {}
    }
    showLikeFlash = true;
    clearTimeout(likeFlashTimer);
    likeFlashTimer = setTimeout(() => {
      showLikeFlash = false;
    }, 650);
  }

  function handleArtTouchStart(e: TouchEvent) {
    entering = false;
    artStartX = e.touches[0].clientX;
    artStartY = e.touches[0].clientY;
    dragAxis = 'none';
    artDragX = 0;
  }
  function handleArtTouchMove(e: TouchEvent) {
    const dx = e.touches[0].clientX - artStartX;
    const dy = e.touches[0].clientY - artStartY;
    if (dragAxis === 'none' && (Math.abs(dx) > 10 || Math.abs(dy) > 10)) {
      dragAxis = Math.abs(dy) >= Math.abs(dx) * 0.9 ? 'y' : 'x';
    }
    if (dragAxis === 'y' && dy > 0) {
      isDraggingSheet = true;
      currentTranslateY = dy;
    } else if (dragAxis === 'x') {
      artDragX = Math.max(-80, Math.min(80, dx * 0.55));
    }
  }
  function handleArtTouchEnd(e: TouchEvent) {
    lastTouchEndMs = Date.now();
    const diffX = e.changedTouches[0].clientX - artStartX;
    const diffY = e.changedTouches[0].clientY - artStartY;
    const wasHorizontal = dragAxis === 'x';
    artDragX = 0;
    if (dragAxis === 'y') {
      isDraggingSheet = false;
      if (currentTranslateY > 90) {
        if (typeof navigator !== 'undefined' && 'vibrate' in navigator) { try { navigator.vibrate(10); } catch {} }
        requestClose();
      }
      currentTranslateY = 0;
      dragAxis = 'none';
      return;
    }
    dragAxis = 'none';
    if (wasHorizontal && Math.abs(diffX) > 95 && Math.abs(diffX) > Math.abs(diffY) * 2.5 && Math.abs(diffY) < 35) {
      if (typeof navigator !== 'undefined' && 'vibrate' in navigator) { try { navigator.vibrate(15); } catch {} }
      if (diffX > 0) onPrev();
      else onNext();
      return;
    }
    if (Math.abs(diffX) < 12 && Math.abs(diffY) < 12) {
      const target = e.target as HTMLElement | null;
      if (target?.closest('button')) return;
      const now = Date.now();
      if (now - lastArtTapMs < 300) {
        lastArtTapMs = 0;
        triggerDoubleTapLike();
      } else {
        lastArtTapMs = now;
      }
    }
  }

  let scrubberEl = $state<HTMLDivElement | null>(null);
  function computeSeekFromPointer(clientX: number): number {
    if (!scrubberEl || durationSecs <= 0) return 0;
    const rect = scrubberEl.getBoundingClientRect();
    const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
    return ratio * durationSecs;
  }
  function handleScrubDown(e: PointerEvent) {
    if (durationSecs <= 0) return;
    scrubberEl?.setPointerCapture(e.pointerId);
    isDraggingScrubber = true;
    dragSeekValue = computeSeekFromPointer(e.clientX);
  }
  function handleScrubMove(e: PointerEvent) {
    if (!isDraggingScrubber) return;
    dragSeekValue = computeSeekFromPointer(e.clientX);
  }
  function handleScrubUp(e: PointerEvent) {
    if (!isDraggingScrubber) return;
    const target = computeSeekFromPointer(e.clientX);
    isDraggingScrubber = false;
    onSeek(target);
  }

  let showTranslation = $state(isTranslationEnabled());
  let translationLang = $state<TranslationLang>(getTranslationLang());
  let isTranslating = $state(false);
  let mobileTranslations = $state<string[]>([]);
  let romanizeOn = $state(isRomanizeEnabled());
  let romanLines = $state<string[]>([]);
  let lyricsOffset = $state(0);
  let userScrollingLyrics = $state(false);
  let lastScrolledLyricIndex = -1;
  let userScrollTimeout: any = null;
  onDestroy(() => {
    clearTimeout(closeTimer);
    clearTimeout(userScrollTimeout);
    clearTimeout(likeFlashTimer);
  });

  let isCjkLyrics = $derived(
    hasCjkOrKana(lyrics?.lines || (lyrics?.plain_lyrics ? lyrics.plain_lyrics.split('\n') : []))
  );
  let effectiveLang = $derived<TranslationLang>(isCjkLyrics ? translationLang : 'id');

  function selectTranslationLang(lang: TranslationLang) {
    if (showTranslation && effectiveLang === lang) {
      setTranslationEnabled(false);
      return;
    }
    setTranslationLang(lang);
    setTranslationEnabled(true);
  }

  $effect(() => {
    const id = currentTrack?.id;
    lyricsOffset = getLyricsOffset(id);
    return subscribeLyricsOffset((updatedId, offset) => {
      if (updatedId === currentTrack?.id) lyricsOffset = offset;
    });
  });

  $effect(() => {
    return subscribeTranslation((val) => {
      showTranslation = val;
    });
  });

  $effect(() => {
    return subscribeTranslationLang((lang) => {
      translationLang = lang;
    });
  });

  $effect(() => {
    const trackId = currentTrack?.id;
    const lang = effectiveLang;
    const lines = lyrics?.lines?.length ? lyrics.lines : lyrics?.plain_lyrics?.split('\n') ?? [];
    mobileTranslations = [];
    isTranslating = false;
    if (!showTranslation || !trackId || !lines.length) return;
    let active = true;
    isTranslating = true;
    getOrFetchTranslation(trackId, lines, lang)
      .then(res => { if (active) mobileTranslations = res; })
      .catch(() => {})
      .finally(() => { if (active) isTranslating = false; });
    return () => { active = false; };
  });

  $effect(() => {
    const trackId = currentTrack?.id;
    const lines = lyrics?.lines?.length ? lyrics.lines : lyrics?.plain_lyrics?.split('\n') ?? [];
    romanLines = [];
    if (!romanizeOn || !isCjkLyrics || !trackId || !lines.length) return;
    let active = true;
    getOrFetchRomanization(trackId, lines)
      .then(res => { if (active) romanLines = res; })
      .catch(() => {});
    return () => { active = false; };
  });

  function onLyricsUserScroll() {
    userScrollingLyrics = true;
    clearTimeout(userScrollTimeout);
    userScrollTimeout = setTimeout(() => {
      userScrollingLyrics = false;
    }, 4000);
  }

  function formatTime(seconds: number): string {
    if (!seconds || isNaN(seconds) || seconds < 0) return '0:00';
    const m = Math.floor(seconds / 60);
    const s = Math.floor(seconds % 60);
    return `${m}:${s < 10 ? '0' : ''}${s}`;
  }

  function formatRemaining(curr: number, dur: number): string {
    if (!dur || dur <= 0 || dur < curr) return '-0:00';
    const rem = Math.max(0, dur - curr);
    return `-${formatTime(rem)}`;
  }

  let activeLyricIndex = $derived(findActiveLyricIndex(lyrics?.lines || [], lyricPos, lyricsOffset));

  $effect(() => {
    void currentTrack?.id;
    void lyrics;
    void activeMode;
    lastScrolledLyricIndex = -1;
    userScrollingLyrics = false;
    clearTimeout(userScrollTimeout);
    if (lyricsContainerEl) lyricsContainerEl.scrollTop = 0;
  });

  $effect(() => {
    // Guard per-index: only scroll when the active line actually changes.
    const idx = activeLyricIndex;
    if (activeMode === 'lyrics' && lyricsContainerEl && idx >= 0 && !userScrollingLyrics && idx !== lastScrolledLyricIndex) {
      lastScrolledLyricIndex = idx;
      const buttons = lyricsContainerEl.querySelectorAll('button');
      buttons[idx]?.scrollIntoView({ behavior: 'auto', block: 'center' });
    }
  });

  let displayProgress = $derived(
    isDraggingScrubber
      ? dragSeekValue
      : (durationSecs > 0 ? Math.min(durationSecs, positionSecs) : positionSecs)
  );

  let progressPercent = $derived(
    durationSecs > 0 ? Math.min(100, Math.max(0, (displayProgress / durationSecs) * 100)) : 0
  );

  let currentLyricTeaser = $derived.by(() => {
    if (lyrics?.lines && lyrics.lines.length > 0) {
      if (activeLyricIndex >= 0 && lyrics.lines[activeLyricIndex]) {
        return lyrics.lines[activeLyricIndex].text.trim() || 'Buka lirik';
      }
      return lyrics.lines[0].text.trim() || 'Buka lirik';
    }
    if (lyrics?.plain_lyrics) {
      return lyrics.plain_lyrics.trim().split('\n')[0] || 'Buka lirik';
    }
    return 'Buka lirik';
  });
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && requestClose()} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class:animate-sheet-expand={entering && !isClosing && !isDraggingSheet}
  class="fixed inset-0 z-50 flex flex-col theme-surface text-white select-none overflow-hidden {isClosing ? 'opacity-0 pointer-events-none transition-[transform,opacity,border-radius] duration-[260ms] ease-[cubic-bezier(0.32,0.72,0,1)]' : isDraggingSheet ? '' : 'transition-[transform,opacity,border-radius] duration-[260ms] ease-[cubic-bezier(0.32,0.72,0,1)]'}"
  style="transform-origin: 50% calc(100% - 92px); transform: {isClosing ? 'translateY(calc(100% - 148px)) scale(0.92)' : `translateY(${Math.max(0, currentTranslateY)}px) scale(${1 - Math.min(0.08, currentTranslateY / 1800)})`}; border-radius: {isClosing ? '20px' : `${currentTranslateY > 0 ? Math.min(28, currentTranslateY * 0.22) : 0}px`}; padding-top: {activeMode === 'artwork' ? '0px' : 'calc(var(--safe-top, 0px) + 0.5rem)'}; padding-bottom: calc(var(--safe-bottom, 0px) + 0.75rem);"
  ontouchmove={handleTouchMove}
  ontouchend={handleTouchEnd}
  ontouchcancel={cancelDrag}
>
  {#if activeMode !== 'artwork'}
    <!-- TOP DRAG HANDLE BAR (Lyrics & Queue) -->
    <button type="button" aria-label="Kembali ke sampul"
      class="w-full h-8 flex justify-center items-center touch-none shrink-0"
      style="touch-action: none"
      onclick={() => activeMode = 'artwork'}
      ontouchstart={handleHeaderTouchStart}
    >
      <div class="w-10 h-1 rounded-full bg-white/40"></div>
    </button>

    {#if activeMode === 'queue'}
      <!-- BIT-CHORD COMPACT QUEUE TOP TRACK HEADER -->
      <div
        class="px-5 pt-1 pb-2 flex items-center justify-between gap-3 shrink-0 touch-none"
        ontouchstart={handleHeaderTouchStart}
      >
        <div class="flex items-center gap-3 min-w-0 flex-1">
          <button
            type="button"
            onclick={() => (activeMode = 'artwork')}
            class="h-11 w-11 rounded-xl overflow-hidden bg-white/10 ring-1 ring-white/10 shrink-0 active:scale-95 transition-transform"
            title="Back to Artwork"
          >
            {#if currentTrack?.thumbnail_url}
              <img src={getHighResCoverUrl(currentTrack.thumbnail_url, 'thumb')} alt="" class="w-full h-full object-cover" />
            {:else}
              <div class="w-full h-full flex items-center justify-center text-white/30">
                <Icon name="music" size={18} />
              </div>
            {/if}
          </button>
          <div class="min-w-0 flex-1">
            <div class="text-sm font-bold text-white truncate leading-tight">{currentTrack?.title || 'Not Playing'}</div>
            <div class="text-xs text-white/65 truncate mt-0.5">{currentTrack?.artist || 'Unknown Artist'}</div>
          </div>
        </div>
        <button
          type="button"
          onclick={() => currentTrack && onOpenActions(currentTrack)}
          class="h-9 w-9 rounded-full bg-white/[0.16] active:bg-white/[0.26] flex items-center justify-center text-white transition-colors shrink-0"
          title="Track Options"
        >
          <Icon name="more-horizontal" size={18} />
        </button>
      </div>
    {:else}
      <!-- LYRICS COMPACT HEADER BAR -->
      <div
        class="px-4 pt-0.5 pb-2 flex items-center justify-between gap-2 shrink-0 touch-none"
        ontouchstart={handleHeaderTouchStart}
      >
        <button
          type="button"
          onclick={requestClose}
          class="h-11 w-11 rounded-full flex items-center justify-center text-white/85 active:bg-white/10 transition-colors shrink-0"
          title="Kecilkan pemutar" aria-label="Kecilkan pemutar"
        >
          <Icon name="chevron-down" size={20} />
        </button>
        <span class="text-[11px] font-semibold text-white/65 uppercase tracking-[0.12em] truncate max-w-[60vw]">
          {currentTrack?.album || audioInfo.badgeLabel}
        </span>
        <button
          type="button"
          onclick={() => currentTrack && onOpenActions(currentTrack)}
          class="h-9 w-9 rounded-full bg-white/[0.16] active:bg-white/[0.26] flex items-center justify-center text-white transition-colors shrink-0"
          title="Track Options"
        >
          <Icon name="more-horizontal" size={18} />
        </button>
      </div>
    {/if}
  {/if}

  <!-- CENTER STAGE (Full-Bleed Artwork / Lyrics / Queue) -->
  <div class="flex-1 flex flex-col min-h-0 {activeMode === 'artwork' ? 'px-0' : activeMode === 'lyrics' ? 'px-3 sm:px-4 justify-start' : 'px-5 sm:px-6'} overflow-hidden">
    {#if activeMode === 'artwork'}
      <div
        class="flex-1 relative w-full min-h-0 overflow-hidden cursor-pointer touch-pan-y"
        ontouchstart={handleArtTouchStart}
        ontouchmove={handleArtTouchMove}
        ontouchend={handleArtTouchEnd}
        ondblclick={(e) => {
          if (Date.now() - lastTouchEndMs < 700) return;
          if ((e.target as HTMLElement | null)?.closest('button')) return;
          triggerDoubleTapLike();
        }}
      >
        <!-- Floating Top Grab Pill -->
        <button
          type="button"
          onclick={requestClose}
          ontouchstart={handleHeaderTouchStart}
          aria-label="Close Now Playing"
          class="absolute inset-x-0 top-0 pt-[calc(var(--safe-top,0px)+0.75rem)] pb-4 flex justify-center z-20 touch-none bg-gradient-to-b from-black/35 to-transparent"
        >
          <span class="w-10 h-1 rounded-full bg-white/55 shadow"></span>
        </button>

        <!-- Crisp Floating Album Sleeve -->
        <div
          class="relative flex items-center justify-center w-full h-full px-7 pt-11 pb-4 [container-type:size]"
          style="transform: translateX({artDragX}px); transition: {artDragX !== 0 ? 'none' : 'transform 240ms cubic-bezier(0.22, 1, 0.36, 1)'};"
        >
          <div class="relative aspect-square w-[min(100cqh,100%,330px)] rounded-2xl overflow-hidden bg-neutral-900 transition-[transform,opacity] duration-300 ease-[cubic-bezier(0.32,0.72,0,1)] {isPlaying ? 'scale-100' : 'scale-95 opacity-90'}">
            {#key currentTrack?.id}
              <PlayerCover src={currentTrack?.thumbnail_url} />
            {/key}
          </div>
        </div>

        {#if showLikeFlash}
          <div class="pointer-events-none absolute inset-0 z-30 flex items-center justify-center">
            <div class="w-20 h-20 rounded-full bg-black/55 backdrop-blur-md flex items-center justify-center text-white shadow-2xl animate-in zoom-in-75 fade-in duration-150">
              <Icon name="heart" size={38} filled={likeFlashFilled} isPop={true} />
            </div>
          </div>
        {/if}
      </div>

    {:else if activeMode === 'lyrics'}
      <div class="flex items-center justify-between px-2 pt-0.5 pb-2.5 border-b border-white/10 shrink-0">
        <span class="text-[11px] font-semibold text-white/55 uppercase tracking-wider">
          Lirik
        </span>
        <div class="flex items-center gap-1.5">
          {#if isCjkLyrics}
            <div class="flex items-center rounded-full bg-white/[0.08] p-0.5 border border-white/10">
              <button
                type="button"
                onclick={() => selectTranslationLang('id')}
                class="px-2.5 py-0.5 rounded-full text-[11px] font-semibold transition-[background-color,color,transform,opacity,width,height] cursor-pointer {showTranslation && effectiveLang === 'id' ? 'bg-white text-black shadow-sm' : 'text-white/75 hover:text-white'}"
                title="Translate to Indonesian"
              >
                {isTranslating && showTranslation && effectiveLang === 'id' ? '...' : 'ID'}
              </button>
              <button
                type="button"
                onclick={() => selectTranslationLang('en')}
                class="px-2.5 py-0.5 rounded-full text-[11px] font-semibold transition-[background-color,color,transform,opacity,width,height] cursor-pointer {showTranslation && effectiveLang === 'en' ? 'bg-white text-black shadow-sm' : 'text-white/75 hover:text-white'}"
                title="Translate to English"
              >
                {isTranslating && showTranslation && effectiveLang === 'en' ? '...' : 'EN'}
              </button>
              <button
                type="button"
                onclick={() => {
                  romanizeOn = toggleRomanize();
                  if (!romanizeOn) romanLines = [];
                }}
                class="px-2.5 py-0.5 rounded-full text-[11px] font-semibold transition-[background-color,color,transform,opacity,width,height] cursor-pointer {romanizeOn ? 'bg-white text-black shadow-sm' : 'text-white/75 hover:text-white'}"
                title="Romanize (Latin)"
              >
                ROM
              </button>
            </div>
          {:else}
            <button
              type="button"
              onclick={() => {
                setTranslationLang('id');
                toggleTranslation();
              }}
              class="px-3 py-1 rounded-full text-[11px] font-semibold transition-[background-color,color,transform,opacity,width,height] cursor-pointer {showTranslation ? 'bg-white text-black shadow-sm' : 'bg-white/10 text-white/80 hover:text-white'}"
              title="Indonesian Translation"
            >
              {isTranslating && showTranslation ? '...' : 'ID'}
            </button>
          {/if}
        </div>
      </div>

      <div class="relative flex-1 min-h-0 flex flex-col">
        <div
          bind:this={lyricsContainerEl}
          onwheel={onLyricsUserScroll}
          ontouchstart={(event) => {
            onLyricsUserScroll();
            if (event.currentTarget.scrollTop <= 1 && event.touches.length === 1) {
              handleHeaderTouchStart(event);
              lyricPull = true;
            }
          }}
          style="mask-image: linear-gradient(to bottom, transparent 0%, black 8%, black 88%, transparent 100%); -webkit-mask-image: linear-gradient(to bottom, transparent 0%, black 8%, black 88%, transparent 100%);"
          class="flex-1 overflow-y-auto overscroll-contain no-scrollbar py-10 space-y-5 text-left min-h-0 px-2"
        >
          {#if lyrics?.lines && lyrics.lines.length > 0}
            {#each lyrics.lines as line, i}
              {@const distance = Math.abs(i - activeLyricIndex)}
              {@const isCurrent = i === activeLyricIndex}
              <button
                type="button"
                onclick={() => onSeek(line.start_secs ?? line.start_time ?? 0)}
                class="w-full text-left font-black transition-[color,opacity] duration-150 block py-1.5 {isCurrent ? 'text-2xl sm:text-3xl text-white opacity-100' : distance === 1 ? 'text-xl sm:text-2xl text-white/60 hover:opacity-80' : 'text-lg sm:text-xl text-white/45 hover:opacity-60'}"
              >
                <div class="leading-snug"><TimedLyric {line} position={i === activeLyricIndex ? lyricPos + lyricsOffset : null} /></div>
                {#if showTranslation && mobileTranslations[i] && mobileTranslations[i].trim().toLowerCase() !== line.text.trim().toLowerCase()}
                  <div class="text-xs sm:text-sm font-medium mt-0.5 transition-colors duration-200 {isCurrent ? 'text-white/75' : distance === 1 ? 'text-white/50' : 'text-white/35'}">
                    {mobileTranslations[i]}
                  </div>
                {/if}
                {#if romanLines[i] && romanLines[i] !== line.text}
                  <div class="text-xs font-medium mt-0.5 transition-colors duration-200 {isCurrent ? 'text-white/60' : distance === 1 ? 'text-white/40' : 'text-white/25'}">
                    {romanLines[i]}
                  </div>
                {/if}
              </button>
            {/each}
          {:else if lyrics?.plain_lyrics}
            <div class="space-y-4 py-4 text-left">
              {#each lyrics.plain_lyrics.split('\n') as pLine, i}
                <div>
                  <p class="text-base sm:text-lg text-white/80 font-medium leading-relaxed">{pLine}</p>
                  {#if showTranslation && mobileTranslations[i] && mobileTranslations[i].trim().toLowerCase() !== pLine.trim().toLowerCase()}
                    <p class="text-xs sm:text-sm text-white/50 font-normal mt-0.5">{mobileTranslations[i]}</p>
                  {/if}
                  {#if romanLines[i] && romanLines[i] !== pLine}
                    <p class="text-xs text-white/40 font-normal mt-0.5">{romanLines[i]}</p>
                  {/if}
                </div>
              {/each}
            </div>
          {:else}
            <div class="flex flex-col items-center justify-center h-full text-white/40 gap-3">
              <Icon name="lyrics" size={40} class="text-white/30" />
              <span class="text-sm font-medium">{lyricsLoading ? 'Memuat lirik…' : 'Lirik belum tersedia'}</span>
            </div>
          {/if}
        </div>

        {#if userScrollingLyrics && activeLyricIndex >= 0}
          <button
            type="button"
            onclick={() => {
              userScrollingLyrics = false;
              const buttons = lyricsContainerEl?.querySelectorAll('button');
              buttons?.[activeLyricIndex]?.scrollIntoView({ behavior: 'smooth', block: 'center' });
            }}
            class="absolute bottom-3 left-1/2 -translate-x-1/2 z-20 px-3.5 py-1.5 rounded-full bg-white text-black text-xs font-semibold flex items-center gap-1.5 shadow-xl active:scale-95 transition-transform cursor-pointer"
          >
            <Icon name="chevron-down" size={14} />
            <span>Sync</span>
          </button>
        {/if}
      </div>

    {:else if activeMode === 'queue'}
      <!-- BITCHORD QUEUE SCREEN: Now Playing + AutoPlay List -->
      <div class="flex-1 overflow-y-auto no-scrollbar py-2 min-h-0 space-y-4">
        <h2 class="text-2xl font-bold text-white tracking-tight">Queue</h2>

        <!-- Now Playing item -->
        <div class="space-y-2">
          <div class="text-xs font-semibold text-white/60">Now playing</div>
          {#if currentTrack}
            <div class="flex items-center gap-3 p-2.5 rounded-2xl bg-white/[0.1] ring-1 ring-white/[0.08]">
              <img src={getHighResCoverUrl(currentTrack.thumbnail_url, 'thumb')} alt="" class="h-11 w-11 rounded-xl object-cover shrink-0" />
              <div class="min-w-0 flex-1">
                <div class="text-sm font-semibold text-white truncate">{currentTrack.title}</div>
                <div class="text-xs text-white/65 truncate mt-0.5">{currentTrack.artist}</div>
              </div>
              <Icon name="equalizer" size={18} class="text-white shrink-0 mr-1" />
            </div>
          {/if}
        </div>

        <!-- AutoPlay Section -->
        <div class="space-y-1.5">
          <div class="flex items-center gap-2.5 pt-1">
            <Icon name="infinity" size={18} class="text-white/75 shrink-0" />
            <div class="min-w-0">
              <div class="text-sm font-bold text-white leading-tight">AutoPlay</div>
              <div class="text-[11px] text-white/55">Similar music, selected to play next</div>
            </div>
          </div>

          <div class="space-y-0.5 pt-1">
            {#each queue.slice(queueIndex + 1, queueIndex + 15) as t, idx}
              {@const actualIdx = queueIndex + 1 + idx}
              <div
                draggable="true"
                ondragstart={() => (draggedQueueIdx = actualIdx)}
                ondragover={(e) => e.preventDefault()}
                ondrop={(e) => {
                  e.preventDefault();
                  if (draggedQueueIdx >= 0 && draggedQueueIdx !== actualIdx) {
                    onMoveQueueTrack?.(draggedQueueIdx, actualIdx);
                  }
                  draggedQueueIdx = -1;
                }}
                class="flex items-center gap-3 py-2 px-1 rounded-2xl active:bg-white/10 transition-colors {draggedQueueIdx === actualIdx ? 'opacity-50' : ''}"
              >
                <span class="text-white/35 text-sm font-mono leading-none px-1 select-none cursor-grab active:cursor-grabbing" title="Drag to reorder" aria-label="Drag handle">=</span>
                <img src={getHighResCoverUrl(t.thumbnail_url, 'thumb')} alt="" loading="lazy" decoding="async" class="h-11 w-11 rounded-xl object-cover shrink-0" />
                <button
                  type="button"
                  onclick={() => onPlayQueueTrack(actualIdx)}
                  class="min-w-0 flex-1 text-left"
                >
                  <div class="text-sm font-semibold text-white truncate">{t.title}</div>
                  <div class="text-xs text-white/60 truncate mt-0.5">{t.artist}</div>
                </button>
                {#if onRemoveQueueTrack}
                  <button
                    type="button"
                    onclick={(e) => {
                      e.stopPropagation();
                      onRemoveQueueTrack(actualIdx);
                    }}
                    class="h-8 w-8 rounded-full flex items-center justify-center text-white/40 hover:text-white active:bg-white/10 shrink-0 transition-colors cursor-pointer"
                    title="Remove from queue"
                    aria-label={`Remove ${t.title} from queue`}
                  >
                    <Icon name="x" size={14} />
                  </button>
                {/if}
              </div>
            {/each}
          </div>
        </div>
      </div>
    {/if}
  </div>

  <!-- BOTTOM CONTROLS STAGE -->
  <div class="px-6 pt-1 pb-1 shrink-0 flex flex-col {activeMode === 'lyrics' ? 'gap-2' : 'gap-2.5'}">
    {#if activeMode === 'artwork'}
      {#if isBuffering}
        <div class="flex items-center justify-between text-xs font-medium tabular-nums h-10">
          <span class="text-white/80">{reservePercent ? `Menyiapkan ${reservePercent}%` : 'Memuat audio…'}</span>
          {#if reservePercent}
            <button type="button" onclick={onTogglePlay} class="h-10 px-1 font-semibold text-white active:opacity-70">Putar sekarang</button>
          {/if}
        </div>
      {:else if lyrics?.lines?.length || lyrics?.plain_lyrics}
        <button type="button" onclick={() => (activeMode = 'lyrics')} class="flex items-center justify-center gap-2 h-10 text-xs text-white/65 active:text-white">
          <Icon name="music" size={14} class="shrink-0" />
          <span class="truncate">{currentLyricTeaser}</span>
        </button>
      {/if}

      <!-- Title & Artist + Signal Path + Heart & More -->
      <div class="flex items-start justify-between gap-1 pt-0.5">
        <div class="min-w-0 flex-1">
          <h2 class="text-[21px] font-semibold text-white line-clamp-2 tracking-tight leading-tight [overflow-wrap:anywhere]">
            {currentTrack?.title || 'Not Playing'}
          </h2>
          <button
            type="button"
            onclick={() => currentTrack && onGoToArtist(currentTrack.artist, currentTrack.artist_id)}
            class="text-[13.5px] font-medium text-white/70 active:text-white truncate mt-0.5 block text-left max-w-full"
          >
            {currentTrack?.artist || 'Unknown Artist'}
          </button>
          {#if currentStream && !isBuffering}
          <div
            class="inline-flex items-center gap-1.5 text-[11px] text-white/60 mt-1 cursor-default"
            title="Kualitas audio saat ini"
          >
            <span class="w-1.5 h-1.5 rounded-full {isDspActive ? 'bg-white' : 'bg-[#F5F5F7]/70'}"></span>
            <span>{audioInfo.isFlac ? 'FLAC 24-bit' : audioInfo.pillSubtext}<span class="max-[360px]:hidden"> · {isDspActive ? 'DSP' : 'Direct'}</span></span>
          </div>
          {/if}
        </div>

        <div class="flex items-center shrink-0 pt-0.5">
          <button
            type="button"
            onclick={onToggleLike}
            class="h-10 w-10 rounded-full flex items-center justify-center active:scale-90 transition-transform {isLiked ? '' : 'text-white/55 hover:text-white'}"
            style={isLiked ? 'color: var(--accent-primary, #f5f5f5)' : ''}
            aria-label={isLiked ? 'Remove from Favorites' : 'Favorite'}
            title={isLiked ? 'Remove from Favorites' : 'Favorite'}
          >
            <Icon name="heart" size={19} filled={isLiked} isPop={isLiked} />
          </button>
          <button
            type="button"
            onclick={() => currentTrack && onOpenActions(currentTrack)}
            class="h-10 w-10 rounded-full flex items-center justify-center text-white/70 active:bg-white/10"
            aria-label="Track Options"
            title="Track Options"
          >
            <Icon name="more-horizontal" size={18} />
          </button>
        </div>
      </div>

    {:else if activeMode === 'queue'}
      <!-- Inline Lyric Teaser in Queue Mode -->
      <button
        type="button"
        onclick={() => (activeMode = 'lyrics')}
        class="w-full py-0.5 flex items-center gap-2 text-left text-white/75 active:text-white select-none"
      >
        <Icon name="music" size={13} class="text-white/60 shrink-0" />
        <span class="text-[13px] font-medium truncate flex-1">{currentLyricTeaser}</span>
        <Icon name="chevron-right" size={14} class="text-white/45 shrink-0" />
      </button>

    {:else if activeMode === 'lyrics'}
      <!-- Compact Title Row for Full-Screen Lyrics Mode -->
      <div class="flex items-center justify-between gap-2 pt-0.5">
        <div class="min-w-0 flex-1">
          <div class="text-sm font-bold text-white truncate leading-tight">{currentTrack?.title || 'Not Playing'}</div>
          <div class="text-[11px] text-white/60 truncate leading-tight mt-0.5">{currentTrack?.artist || 'Unknown Artist'}</div>
        </div>
        <div class="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onclick={onToggleLike}
            class="h-8 w-8 rounded-full flex items-center justify-center active:scale-90 transition-transform {isLiked ? '' : 'text-white/55'}"
            style={isLiked ? 'color: var(--accent-primary, #f5f5f5)' : ''}
            title={isLiked ? 'Remove from Favorites' : 'Favorite'}
          >
            <Icon name="heart" size={18} filled={isLiked} isPop={isLiked} />
          </button>
          <button
            type="button"
            onclick={() => (activeMode = 'artwork')}
            class="px-2.5 py-1 rounded-full bg-white/[0.14] hover:bg-white/[0.22] text-[11px] font-semibold text-white active:scale-95 transition-[background-color,color,transform,opacity,width,height] flex items-center gap-1"
            title="Kembali ke sampul"
          >
            <Icon name="disc" size={15} />
            <span>Sampul</span>
          </button>
        </div>
      </div>
    {/if}

    <!-- CLEAN WHITE SCRUBBER BAR -->
    <div class="w-full space-y-1">
      <div
        bind:this={scrubberEl}
        role="slider"
        tabindex="0"
        aria-label="Seek track position"
        aria-valuemin={0}
        aria-valuemax={durationSecs || 100}
        aria-valuenow={displayProgress}
        onpointerdown={handleScrubDown}
        onpointermove={handleScrubMove}
        onpointerup={handleScrubUp}
        onpointercancel={handleScrubUp}
        class="relative flex items-center h-6 cursor-pointer touch-none select-none"
      >
        <div class="w-full {isDraggingScrubber ? 'h-1.5' : 'h-[3.5px]'} rounded-full bg-white/25 overflow-visible relative transition-[height] duration-100">
          <div
            class="h-full rounded-full relative"
            style="width: {progressPercent}%; background-color: var(--accent-primary, #ffffff);"
          >
            <div
              class="absolute right-0 top-1/2 -translate-y-1/2 translate-x-1/2 rounded-full shadow-md transition-transform {isDraggingScrubber ? 'w-3.5 h-3.5 scale-110' : 'w-2.5 h-2.5'}"
              style="background-color: var(--accent-primary, #ffffff);"
            ></div>
          </div>
        </div>
      </div>
      <div class="flex items-center justify-between text-[11px] text-white/65 tabular-nums font-medium">
        <span>{formatTime(displayProgress)}</span>
        <span>{formatRemaining(displayProgress, durationSecs)}</span>
      </div>
    </div>

    <!-- MODERN PROPORTIONATE TRANSPORT CONTROLS -->
    <div class="flex items-center justify-center gap-8 py-1">
      <button
        type="button"
        onclick={onPrev}
        class="h-11 w-11 rounded-full flex items-center justify-center text-white/90 hover:text-white active:scale-90 transition-transform cursor-pointer"
        aria-label="Previous"
        title="Previous"
      >
        <Icon name="skip-back" size={22} class="text-white" />
      </button>

      <button
        type="button"
        onclick={onTogglePlay}
        disabled={isBuffering && !reservePercent}
        class="rm-btn-play h-14 w-14 rounded-full flex items-center justify-center cursor-pointer"
        aria-label={isBuffering ? (reservePercent ? 'Putar sekarang' : 'Memuat audio') : isPlaying ? 'Pause' : 'Play'}
        title={isBuffering && reservePercent ? 'Menyiapkan audio ' + reservePercent + '% · Putar sekarang' : isPlaying ? 'Pause' : 'Play'}
      >
        {#if isBuffering && reservePercent}
          <ReserveIcon percent={reservePercent} size={22} />
        {:else if isBuffering}
          <div class="h-5 w-5 animate-spin rounded-full border-2 border-current/25 border-t-current"></div>
        {:else if isPlaying}
          <Icon name="pause" size={24} class="text-current" />
        {:else}
          <Icon name="play" size={24} filled={true} class="text-current" />
        {/if}
      </button>

      <button
        type="button"
        onclick={onNext}
        class="h-11 w-11 rounded-full flex items-center justify-center text-white/90 hover:text-white active:scale-90 transition-transform cursor-pointer"
        aria-label="Next"
        title="Next"
      >
        <Icon name="skip-forward" size={22} class="text-white" />
      </button>
    </div>

    {#if activeMode !== 'lyrics'}
      {#if activeMode === 'queue'}
        <!-- BITCHORD 5-BUTTON QUEUE DOCK: Lyrics | [Shuffle | Repeat | AutoPlay] | Queue -->
        <div class="flex items-center justify-between px-2 pt-1">
          <button
            type="button"
            onclick={() => (activeMode = 'lyrics')}
            class="h-10 w-10 rounded-xl flex items-center justify-center text-white/75 active:scale-90 transition-transform"
            title="Lyrics"
          >
            <Icon name="lyrics" size={20} />
          </button>

          <div class="rounded-full bg-white/[0.08] ring-1 ring-inset ring-white/[0.09] p-1 flex items-center gap-1">
            <button
              type="button"
              onclick={onToggleShuffle}
              class="h-8 w-10 rounded-full flex items-center justify-center active:scale-90 transition-[background-color,color,transform] relative {isShuffled ? 'bg-white/[0.12]' : 'text-white/60 hover:text-white'}"
              style={isShuffled ? 'color: var(--accent-primary, #2dd4bf);' : ''}
              title="Shuffle ({shuffleMode})"
              aria-label="Shuffle"
            >
              <Icon name="shuffle" size={16} />
              {#if shuffleMode === 'enhanced'}
                <span class="absolute top-1 right-1.5 w-1 h-1 rounded-full" style="background-color: var(--accent-primary, #2dd4bf);"></span>
              {/if}
            </button>

            <button
              type="button"
              onclick={onCycleRepeat}
              class="h-8 w-10 rounded-full flex items-center justify-center active:scale-90 transition-[background-color,color,transform] {repeatMode !== 'off' ? 'bg-white/[0.12]' : 'text-white/60 hover:text-white'}"
              style={repeatMode !== 'off' ? 'color: var(--accent-primary, #2dd4bf);' : ''}
              title="Repeat ({repeatMode})"
              aria-label="Repeat"
            >
              <Icon name="repeat" size={16} {repeatMode} />
            </button>

            <button
              type="button"
              onclick={onToggleRadio}
              class="h-8 w-10 rounded-full flex items-center justify-center active:scale-90 transition-[background-color,color,transform] {radioMode ? 'bg-white/[0.12]' : 'text-white/60 hover:text-white'}"
              style={radioMode ? 'color: var(--accent-primary, #2dd4bf);' : ''}
              title="AutoPlay"
              aria-label="AutoPlay"
            >
              <Icon name="infinity" size={17} />
            </button>
          </div>

          <button
            type="button"
            onclick={() => (activeMode = 'artwork')}
            class="h-10 w-10 rounded-xl bg-white/[0.22] text-white flex items-center justify-center active:scale-90 transition-transform"
            title="Back to Artwork"
          >
            <Icon name="queue" size={20} />
          </button>
        </div>
      {:else}
        <!-- CLEAN 4-ICON BOTTOM DOCK: Lyrics | Devices | Audio & EQ | Queue -->
        <div class="flex items-center justify-around pt-1 text-white/70">
          <button
            type="button"
            onclick={() => (activeMode = 'lyrics')}
            class="p-2.5 rounded-xl hover:text-white active:text-white active:scale-90 transition-[background-color,color,transform,opacity,width,height] cursor-pointer"
            title="Lyrics"
            aria-label="Lyrics"
          >
            <Icon name="lyrics" size={19} />
          </button>

          {#if onOpenDevices}
            <button
              type="button"
              onclick={(e) => {
                e.stopPropagation();
                onOpenDevices?.();
              }}
              class="relative p-2.5 rounded-xl hover:text-white active:text-white active:scale-90 transition-[background-color,color,transform,opacity,width,height] cursor-pointer {remoteTargetDeviceId ? 'text-white' : ''}"
              title={remoteTargetDeviceId ? 'Pemutaran dialihkan — Perangkat' : 'Perangkat'}
              aria-label="Devices"
            >
              <Icon name="devices" size={19} />
              {#if remoteTargetDeviceId}
                <span class="absolute top-2 right-2 w-1.5 h-1.5 rounded-full" style="background-color: var(--accent-primary, #2dd4bf);" aria-hidden="true"></span>
              {/if}
            </button>
          {/if}

          <button
            type="button"
            onclick={() => onOpenAudioFx?.()}
            class="relative p-2.5 rounded-xl hover:text-white active:text-white active:scale-90 transition-[background-color,color,transform,opacity,width,height] cursor-pointer {isDspActive ? 'text-white' : ''}"
            title="Audio & EQ"
            aria-label="Audio and Equalizer"
          >
            <Icon name="sliders" size={19} />
            {#if isDspActive}
              <span class="absolute top-2 right-2 w-1.5 h-1.5 rounded-full" style="background-color: var(--accent-primary, #2dd4bf);" aria-hidden="true"></span>
            {/if}
          </button>

          <button
            type="button"
            onclick={() => (activeMode = 'queue')}
            class="p-2.5 rounded-xl hover:text-white active:text-white active:scale-90 transition-[background-color,color,transform,opacity,width,height] cursor-pointer"
            title="Queue"
            aria-label="Queue"
          >
            <Icon name="queue" size={19} />
          </button>
        </div>
      {/if}
    {/if}
  </div>
</div>
