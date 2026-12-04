(() => {
  'use strict';

  const SPEEDS = [1, 1.25, 1.5, 1.75, 2];
  const QUALITIES = [
    { id: 'original', label: 'Original', shortLabel: 'Orig', desc: 'Sem recodificar (0% CPU)', est: 'Máx.' },
    { id: '720p', label: '720p HD', shortLabel: '720p', desc: 'HD leve em Wi-Fi/5G', est: '~650 MB/h' },
    { id: '480p', label: '480p Móvel', shortLabel: '480p', desc: 'Equilíbrio no 4G/5G', est: '~350 MB/h' },
    { id: '360p', label: '360p Econômico', shortLabel: '360p', desc: 'Poupa dados móveis', est: '~180 MB/h' },
    { id: 'audio', label: 'Somente Áudio', shortLabel: 'Áudio', desc: 'AAC 64k (com cache)', est: '~30 MB/h' },
  ];

  const state = {
    route: { name: 'library', courseId: null, lessonId: null, tab: null },
    library: null,
    filterStatus: 'all',
    librarySearch: '',
    isScanning: false,

    course: null,
    activeLessonId: null,
    notes: [],
    activeTab: 'notes',
    syllabusSearch: '',
    expandedModules: new Set(),
    drawerOpen: false,
    modalOpen: false,

    speed: loadNumber('sabia_speed', 1),
    autoplay: loadBool('sabia_autoplay', true),
    volume: loadNumber('sabia_volume', 1),
    muted: loadBool('sabia_muted', false),
    quality: loadQuality(),
    dataSaver: loadBool('sabia_data_saver', false),
    cellularHintDismissed: loadBool('sabia_cellular_hint_dismissed', false),
    transcodeEnabled: false,
    streamOffsetSeconds: 0,
    knownDurationSeconds: 0,
    seekVideoTo: null,
    activeSubtitleIndex: 0,
    openPlayerMenu: null,

    noteTimestamp: 0,
    noteTimestampLocked: false,
    editingNoteId: null,
    lastSavedAtMs: 0,
    lastSavedPos: -1,
    activeLessonMeta: null,
    controlsHideTimer: null,
    seekFlashTimer: null,

    syncStatus: navigator.onLine ? 'saved' : 'offline',
    syncLabel: navigator.onLine ? 'Sincronizado' : 'Sem rede',
  };

  function loadNumber(key, fallback) {
    try {
      const raw = localStorage.getItem(key);
      if (raw === null) return fallback;
      const num = Number(raw);
      return Number.isFinite(num) ? num : fallback;
    } catch {
      return fallback;
    }
  }

  function loadBool(key, fallback) {
    try {
      const raw = localStorage.getItem(key);
      if (raw === null) return fallback;
      return raw === 'true';
    } catch {
      return fallback;
    }
  }

  function savePref(key, value) {
    try {
      localStorage.setItem(key, String(value));
    } catch {
      // ignore storage errors
    }
  }

  function loadQuality() {
    try {
      const raw = localStorage.getItem('sabia_quality');
      return QUALITIES.some((q) => q.id === raw) ? raw : 'original';
    } catch {
      return 'original';
    }
  }

  function getQualityMeta(id) {
    return QUALITIES.find((q) => q.id === id) || QUALITIES[0];
  }

  function getEffectiveQuality() {
    return state.transcodeEnabled ? state.quality : 'original';
  }

  function isOffsetStreamQuality(q) {
    return q === '720p' || q === '480p' || q === '360p';
  }

  function isLikelyIosSafari() {
    const ua = navigator.userAgent || '';
    const isIos =
      /iPad|iPhone|iPod/.test(ua) ||
      (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
    if (!isIos) return false;
    const v = document.createElement('video');
    return Boolean(v.canPlayType('application/vnd.apple.mpegurl'));
  }

  function isCellularConnection() {
    const conn = navigator.connection || navigator.mozConnection || navigator.webkitConnection;
    if (!conn) return false;
    return (
      conn.saveData === true ||
      conn.type === 'cellular' ||
      conn.effectiveType === '2g' ||
      conn.effectiveType === '3g' ||
      conn.effectiveType === 'slow-2g'
    );
  }

  function buildStreamUrl(lessonId, quality, startSeconds = 0) {
    const id = encodeURIComponent(lessonId);
    if (!state.transcodeEnabled || quality === 'original') {
      return `/api/stream/${id}`;
    }
    if (quality === 'audio') {
      return `/api/stream/${id}?quality=audio`;
    }
    const start = Math.max(0, Number(startSeconds) || 0);
    if (isLikelyIosSafari()) {
      return `/api/hls/${id}/${encodeURIComponent(quality)}/index.m3u8?start=${Math.floor(start)}`;
    }
    return `/api/stream/${id}?quality=${encodeURIComponent(quality)}&start=${start.toFixed(2)}`;
  }

  function buildSubtitleUrl(baseUrl, offsetSeconds = 0) {
    const offset = Math.max(0, Number(offsetSeconds) || 0);
    if (offset <= 0.05) return baseUrl;
    const sep = baseUrl.includes('?') ? '&' : '?';
    return `${baseUrl}${sep}offset=${offset.toFixed(2)}`;
  }

  function getCurrentEffectiveTime(video) {
    if (!video) return 0;
    const raw = Number(video.currentTime) || 0;
    return isOffsetStreamQuality(getEffectiveQuality())
      ? state.streamOffsetSeconds + raw
      : raw;
  }

  function getEffectiveDuration(video, lesson = null) {
    const q = getEffectiveQuality();
    const nativeDur = video && Number.isFinite(video.duration) && video.duration > 0 ? video.duration : 0;
    if (!isOffsetStreamQuality(q) && nativeDur > 0) {
      return nativeDur;
    }
    const known = Math.max(
      Number(state.knownDurationSeconds) || 0,
      Number(lesson?.duration_seconds) || 0
    );
    if (known > 0) return known;
    return nativeDur > 0 ? state.streamOffsetSeconds + nativeDur : 0;
  }

  function esc(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatTime(secs) {
    const total = Math.max(0, Math.floor(Number(secs) || 0));
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const pad = (n) => String(n).padStart(2, '0');
    return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
  }

  function parseTimeInput(raw) {
    const text = String(raw ?? '').trim();
    if (!text) return null;
    if (/^\d+(\.\d+)?$/.test(text)) {
      const num = Number(text);
      return Number.isFinite(num) && num >= 0 ? num : null;
    }
    const parts = text.split(':').map((p) => p.trim());
    if (parts.length !== 2 && parts.length !== 3) return null;
    const nums = parts.map((p) => (/^\d+$/.test(p) ? Number(p) : NaN));
    if (nums.some((n) => !Number.isFinite(n) || n < 0)) return null;
    if (parts.length === 2) {
      const [m, s] = nums;
      if (s >= 60) return null;
      return m * 60 + s;
    }
    const [h, m, s] = nums;
    if (m >= 60 || s >= 60) return null;
    return h * 3600 + m * 60 + s;
  }

  function formatBytes(bytes) {
    const n = Number(bytes) || 0;
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
    return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function formatRelativeDate(iso) {
    if (!iso) return '';
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return '';
    const diffMin = Math.floor((Date.now() - date.getTime()) / 60000);
    if (diffMin < 1) return 'agora mesmo';
    if (diffMin < 60) return `há ${diffMin} min`;
    const diffHours = Math.floor(diffMin / 60);
    if (diffHours < 24) return `há ${diffHours}h`;
    const diffDays = Math.floor(diffHours / 24);
    if (diffDays === 1) return 'ontem';
    if (diffDays < 30) return `há ${diffDays} dias`;
    return date.toLocaleDateString('pt-BR');
  }

  function renderMarkdownSafe(text) {
    const escaped = esc(text);
    const codeBlocks = [];
    const withPlaceholders = escaped.replace(/```([\s\S]*?)```/g, (_, code) => {
      const idx = codeBlocks.length;
      codeBlocks.push(`<pre><code>${code.trim()}</code></pre>`);
      return `__CODE_BLOCK_${idx}__`;
    });

    const formatted = withPlaceholders
      .split(/\n{2,}/)
      .map((para) => {
        if (/^__CODE_BLOCK_\d+__$/.test(para.trim())) {
          return para.trim();
        }
        const html = para
          .replace(/`([^`\n]+)`/g, '<code>$1</code>')
          .replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
          .replace(/\*([^*\n]+)\*/g, '<em>$1</em>')
          .replace(/\n/g, '<br />');
        return `<p>${html}</p>`;
      })
      .join('');

    return formatted.replace(/__CODE_BLOCK_(\d+)__/g, (_, i) => codeBlocks[Number(i)] || '');
  }

  function icon(name, cls = 'icon') {
    const paths = {
      search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
      sync: '<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"/><path d="M16 16h5v5"/>',
      play: '<polygon points="6 4 20 12 6 20 6 4" fill="currentColor" stroke="none"/>',
      pause: '<rect x="6" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/><rect x="14" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/>',
      back: '<path d="M19 12H5"/><path d="m12 19-7-7 7-7"/>',
      forward: '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>',
      check: '<polyline points="20 6 9 17 4 12"/>',
      checkCircle: '<circle cx="12" cy="12" r="9"/><path d="m9 12 2 2 4-4"/>',
      folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>',
      note: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>',
      file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/>',
      download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>',
      volume: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a9 9 0 0 1 0 14"/>',
      mute: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/>',
      fullscreen: '<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>',
      exitFullscreen: '<path d="M8 3v3a2 2 0 0 1-2 2H3"/><path d="M21 8h-3a2 2 0 0 1-2-2V3"/><path d="M3 16h3a2 2 0 0 1 2 2v3"/><path d="M16 21v-3a2 2 0 0 1 2-2h3"/>',
      cc: '<rect x="2" y="5" width="20" height="14" rx="2"/><path d="M10 9.5a2.5 2.5 0 1 0 0 5"/><path d="M17 9.5a2.5 2.5 0 1 0 0 5"/>',
      list: '<line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><line x1="3" y1="6" x2="3.01" y2="6"/><line x1="3" y1="12" x2="3.01" y2="12"/><line x1="3" y1="18" x2="3.01" y2="18"/>',
      chevronDown: '<polyline points="6 9 12 15 18 9"/>',
      chevronUp: '<polyline points="18 15 12 9 6 15"/>',
      edit: '<path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.5 2.5a2.12 2.12 0 0 1 3 3L12 15l-4 1 1-4Z"/>',
      trash: '<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
      close: '<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>',
      keyboard: '<rect x="2" y="6" width="20" height="12" rx="2"/><line x1="6" y1="10" x2="6" y2="10"/><line x1="10" y1="10" x2="10" y2="10"/><line x1="14" y1="10" x2="14" y2="10"/><line x1="18" y1="10" x2="18" y2="10"/><line x1="8" y1="14" x2="16" y2="14"/>',
      clock: '<circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15 14"/>',
      skipBack: '<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>',
      skipFwd: '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
      eye: '<path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8Z"/><circle cx="12" cy="12" r="3"/>',
      sliders: '<line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/>',
      headphones: '<path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z"/>',
      signal: '<path d="M2 20h.01"/><path d="M7 20v-4"/><path d="M12 20v-8"/><path d="M17 20v-12"/>',
    };
    return `<svg class="${cls}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths[name] || ''}</svg>`;
  }

  function showToast(message, type = 'info') {
    const root = document.getElementById('toast-root');
    if (!root) return;
    const el = document.createElement('div');
    el.className = `toast ${type === 'success' ? 'is-success' : type === 'error' ? 'is-error' : ''}`;
    el.textContent = message;
    root.appendChild(el);
    setTimeout(() => {
      el.remove();
    }, 3400);
  }

  function setSyncStatus(status, label) {
    state.syncStatus = status;
    state.syncLabel = label;
    document.querySelectorAll('[data-sync-pill]').forEach((el) => {
      el.className = `sync-pill is-${status}`;
      const dotClass =
        status === 'saving'
          ? 'dot-amber'
          : status === 'error' || status === 'offline'
            ? 'dot-error'
            : 'dot-emerald';
      el.innerHTML = `<span class="dot ${dotClass}"></span><span>${esc(label)}</span>`;
    });
  }

  function renderSyncPill() {
    const dotClass =
      state.syncStatus === 'saving'
        ? 'dot-amber'
        : state.syncStatus === 'error' || state.syncStatus === 'offline'
          ? 'dot-error'
          : 'dot-emerald';
    return `<span class="sync-pill is-${state.syncStatus}" data-sync-pill><span class="dot ${dotClass}"></span><span>${esc(state.syncLabel)}</span></span>`;
  }

  function updateBodyScrollLock() {
    document.body.classList.toggle('is-modal-open', Boolean(state.drawerOpen || state.modalOpen));
  }

  async function api(path, options = {}) {
    const opts = { ...options };
    if (opts.body && typeof opts.body !== 'string') {
      opts.headers = { 'Content-Type': 'application/json', ...(opts.headers || {}) };
      opts.body = JSON.stringify(opts.body);
    }

    let res;
    try {
      res = await fetch(`/api${path}`, opts);
    } catch {
      setSyncStatus(
        navigator.onLine ? 'error' : 'offline',
        navigator.onLine ? 'Sem resposta' : 'Offline'
      );
      throw new Error('Falha de conexão com o servidor. Verifique sua rede ou Tailscale.');
    }

    if (!res.ok) {
      let msg = `Erro ${res.status}`;
      try {
        const data = await res.json();
        if (data && data.error) msg = data.error;
      } catch {
        // ignore parse failure
      }
      if (res.status >= 500) {
        setSyncStatus('error', 'Erro no servidor');
      }
      throw new Error(msg);
    }
    return res.json();
  }

  function parseRoute() {
    const path = window.location.pathname.replace(/\/+$/, '') || '/';
    const params = new URLSearchParams(window.location.search);
    if (path.startsWith('/course/')) {
      const courseId = decodeURIComponent(path.slice('/course/'.length).split('/')[0]);
      return {
        name: 'course',
        courseId,
        lessonId: params.get('lesson'),
        tab: params.get('tab') || null,
      };
    }
    return { name: 'library', courseId: null, lessonId: null, tab: null };
  }

  async function navigate(url, replace = false) {
    await flushVideoProgress(true);
    if (replace) {
      window.history.replaceState({}, '', url);
    } else {
      window.history.pushState({}, '', url);
    }
    await handleRouteChange();
  }

  async function handleRouteChange() {
    state.route = parseRoute();
    closeModal();
    state.drawerOpen = false;
    state.openPlayerMenu = null;
    updateBodyScrollLock();
    state.editingNoteId = null;

    if (state.route.name === 'library') {
      document.title = 'Sabiá-Lab — Biblioteca de Cursos';
      await loadLibrary();
    } else if (state.route.name === 'course') {
      if (state.route.tab === 'notes' || state.route.tab === 'materials') {
        state.activeTab = state.route.tab;
      }
      await loadCourse(state.route.courseId, state.route.lessonId);
    }
  }

  async function loadLibrary() {
    try {
      state.library = await api('/library');
      state.transcodeEnabled = Boolean(state.library?.transcode_enabled);
      setSyncStatus('saved', 'Sincronizado');
      renderLibrary();
    } catch (err) {
      renderFatalError(err.message);
    }
  }

  async function triggerRescan() {
    if (state.isScanning) return;
    state.isScanning = true;
    const topBtn = document.getElementById('btn-rescan-top');
    const emptyBtn = document.getElementById('btn-empty-rescan');
    [topBtn, emptyBtn].forEach((btn) => {
      if (!btn) return;
      btn.disabled = true;
      btn.innerHTML = `${icon('sync', 'icon-sm spin')}<span>Escaneando...</span>`;
    });
    setSyncStatus('saving', 'Escaneando...');

    try {
      state.library = await api('/rescan', { method: 'POST' });
      state.transcodeEnabled = Boolean(state.library?.transcode_enabled);
      setSyncStatus('saved', 'Sincronizado');
      showToast('Biblioteca re-escaneada com sucesso.', 'success');
    } catch (err) {
      setSyncStatus('error', 'Falha no scan');
      showToast(err.message, 'error');
    } finally {
      state.isScanning = false;
      renderLibrary();
    }
  }

  async function loadCourse(courseId, requestedLessonId) {
    try {
      const course = await api(`/courses/${encodeURIComponent(courseId)}`);
      state.course = course;
      state.transcodeEnabled = Boolean(course.transcode_enabled);
      document.title = `${course.title} — Sabiá-Lab`;

      const targetLesson =
        findLessonById(course, requestedLessonId) ||
        findLessonById(course, course.active_lesson_id) ||
        firstLessonInCourse(course);

      state.activeLessonId = targetLesson ? targetLesson.id : null;
      state.activeSubtitleIndex = resolveDefaultSubtitleIndex(targetLesson);
      state.expandedModules.clear();
      if (targetLesson) {
        state.expandedModules.add(targetLesson.module_id);
      } else if (course.modules[0]) {
        state.expandedModules.add(course.modules[0].id);
      }

      if (targetLesson && requestedLessonId !== targetLesson.id) {
        const nextUrl = `/course/${encodeURIComponent(course.id)}?lesson=${encodeURIComponent(targetLesson.id)}`;
        window.history.replaceState({}, '', nextUrl);
      }

      await loadNotesForActiveLesson();
      setSyncStatus('saved', 'Sincronizado');
      renderCourseWorkspace();
    } catch (err) {
      renderFatalError(err.message);
    }
  }

  function resolveDefaultSubtitleIndex(lesson) {
    if (!lesson || !lesson.subtitles || lesson.subtitles.length === 0) return -1;
    const defIdx = lesson.subtitles.findIndex((s) => s.default);
    return defIdx >= 0 ? defIdx : 0;
  }

  async function loadNotesForActiveLesson() {
    if (!state.activeLessonId) {
      state.notes = [];
      return;
    }
    try {
      state.notes = await api(`/lessons/${encodeURIComponent(state.activeLessonId)}/notes`);
    } catch {
      state.notes = [];
    }
  }

  function findLessonById(course, lessonId) {
    if (!course || !lessonId) return null;
    for (const mod of course.modules) {
      for (const lesson of mod.lessons) {
        if (lesson.id === lessonId) return { ...lesson, module_title: mod.title };
      }
    }
    return null;
  }

  function firstLessonInCourse(course) {
    for (const mod of course.modules) {
      if (mod.lessons.length > 0) {
        return { ...mod.lessons[0], module_title: mod.title };
      }
    }
    return null;
  }

  function getActiveLesson() {
    return findLessonById(state.course, state.activeLessonId);
  }

  function getActiveLessonPositionIndex() {
    if (!state.course || !state.activeLessonId) return { index: 1, total: 0 };
    let idx = 0;
    for (const mod of state.course.modules) {
      for (const l of mod.lessons) {
        idx += 1;
        if (l.id === state.activeLessonId) {
          return { index: idx, total: state.course.lesson_count };
        }
      }
    }
    return { index: 1, total: state.course.lesson_count };
  }

  function renderFatalError(message) {
    const app = document.getElementById('app');
    app.innerHTML = `
      ${renderHeader({ showBack: true })}
      <main class="page-container">
        <div class="empty-state">
          <h3>Não foi possível carregar os dados</h3>
          <p>${esc(message)}</p>
          <button class="btn btn-primary" id="btn-error-home" type="button">Voltar para a biblioteca</button>
        </div>
      </main>
    `;
    document.getElementById('btn-error-home')?.addEventListener('click', () => navigate('/'));
    bindNavLinks();
  }

  function renderHeader({ showBack = false, course = null } = {}) {
    const progressMarkup = course
      ? `
        <div class="header-progress" id="header-course-progress">
          <div class="header-progress-meta">
            <span>Progresso do curso</span>
            <span class="mono" style="color: var(--primary)">${course.progress_percent}%</span>
          </div>
          <div class="progress-track progress-track-thin">
            <div class="progress-fill ${course.progress_percent === 100 ? 'is-done' : ''}" style="width: ${course.progress_percent}%"></div>
          </div>
        </div>
      `
      : '';

    const mobileProgress = course
      ? `
        <div class="mobile-course-progress" id="mobile-course-progress">
          <div class="progress-track">
            <div class="progress-fill ${course.progress_percent === 100 ? 'is-done' : ''}" style="width: ${course.progress_percent}%"></div>
          </div>
          <span class="mono" style="font-size: 0.7rem; color: var(--primary);">${course.progress_percent}%</span>
        </div>
      `
      : '';

    const rightControls = course
      ? `
        <button class="btn btn-secondary btn-sm mobile-only" id="btn-open-drawer-top" type="button" aria-label="Abrir ementa do curso">
          ${icon('list', 'icon-sm')}
          <span>Ementa</span>
        </button>
        <button class="btn btn-ghost btn-icon desktop-shortcuts-btn" id="btn-shortcuts" title="Atalhos de teclado (?)" type="button" aria-label="Atalhos de teclado">
          ${icon('keyboard')}
        </button>
      `
      : `
        <button class="btn btn-secondary btn-sm" id="btn-rescan-top" type="button" ${state.isScanning ? 'disabled' : ''}>
          ${icon('sync', `icon-sm ${state.isScanning ? 'spin' : ''}`)}
          <span>${state.isScanning ? 'Escaneando...' : 'Escanear'}</span>
        </button>
      `;

    return `
      <header class="topbar">
        <div class="topbar-inner">
          <div class="topbar-left">
            ${showBack ? `
              <button class="btn btn-secondary btn-sm" id="btn-back-library" type="button" aria-label="Voltar para cursos">
                ${icon('back', 'icon-sm')}
                <span class="btn-back-label">Cursos</span>
              </button>
            ` : ''}
            <a href="/" class="brand-link" data-nav="/">
              <img src="/assets/logo.svg" alt="Sabiá-Lab" class="brand-logo" />
              <div class="brand-text">
                ${course ? `
                  <span class="brand-name truncate">${esc(course.title)}</span>
                  ${mobileProgress}
                ` : `
                  <div class="brand-row">
                    <span class="brand-name">Sabiá-Lab</span>
                    <span class="brand-badge">Local</span>
                  </div>
                  <span class="brand-sub truncate">Estudo Pessoal</span>
                `}
              </div>
            </a>
          </div>
          ${progressMarkup}
          <div class="topbar-actions">
            ${rightControls}
          </div>
        </div>
      </header>
    `;
  }

  function renderFooter() {
    return `
      <footer class="site-footer">
        <div class="site-footer-inner">
          <span><strong style="color: var(--primary)">Sabiá-Lab</strong> • Player e anotações offline-first sobre pastas locais</span>
          <span class="mono">SQLite WAL • Streaming HTTP Range</span>
        </div>
      </footer>
    `;
  }

  function getFilteredCourses() {
    const lib = state.library;
    if (!lib) return [];
    const query = state.librarySearch.trim().toLowerCase();
    return lib.courses.filter((c) => {
      const matchesStatus = state.filterStatus === 'all' || c.status === state.filterStatus;
      const matchesSearch =
        !query ||
        c.title.toLowerCase().includes(query) ||
        c.relative_path.toLowerCase().includes(query) ||
        (c.last_lesson_title && c.last_lesson_title.toLowerCase().includes(query));
      return matchesStatus && matchesSearch;
    });
  }

  function renderLibrary() {
    const lib = state.library;
    if (!lib) return;

    const app = document.getElementById('app');
    const cw = lib.continue_watching;
    const cwPercent =
      cw && cw.duration_seconds > 0
        ? Math.min(100, Math.round((cw.position_seconds / cw.duration_seconds) * 100))
        : cw
          ? cw.course_progress_percent
          : 0;

    const heroMarkup = cw
      ? `
        <section class="hero-card">
          <div class="hero-glow"></div>
          <div class="hero-body">
            <div class="hero-kicker">
              <span class="pill pill-amber">
                <span class="dot dot-amber"></span>
                Continuar de onde parou
              </span>
              <span class="mono" style="font-size: 0.78rem; color: var(--on-surface-variant);">
                ${esc(formatRelativeDate(cw.updated_at))}
              </span>
            </div>
            <h1 class="hero-title">${esc(cw.lesson_title)}</h1>
            <p class="hero-subtitle">
              ${esc(cw.course_title)} • ${esc(cw.module_title)} (Aula ${cw.lesson_index} de ${cw.total_lessons_in_course})
            </p>
            <div class="progress-track" style="margin-top: 4px;">
              <div class="progress-fill" style="width: ${cwPercent}%"></div>
            </div>
            <div class="hero-actions">
              <a href="/course/${encodeURIComponent(cw.course_id)}?lesson=${encodeURIComponent(cw.lesson_id)}"
                 class="btn btn-primary"
                 data-nav="/course/${encodeURIComponent(cw.course_id)}?lesson=${encodeURIComponent(cw.lesson_id)}">
                ${icon('play', 'icon-sm')}
                <span>Continuar aula (${formatTime(cw.position_seconds)})</span>
              </a>
              <a href="/course/${encodeURIComponent(cw.course_id)}?lesson=${encodeURIComponent(cw.lesson_id)}&tab=notes"
                 class="btn btn-secondary"
                 data-nav="/course/${encodeURIComponent(cw.course_id)}?lesson=${encodeURIComponent(cw.lesson_id)}&tab=notes">
                ${icon('note', 'icon-sm')}
                <span>Anotações rápidas</span>
              </a>
            </div>
          </div>
          <div class="hero-stats">
            <div class="hero-metrics">
              <div class="metric-box">
                <span class="metric-label">Progresso do curso</span>
                <span class="metric-value" style="color: var(--primary)">${cw.course_progress_percent}%</span>
              </div>
              <div class="metric-box">
                <span class="metric-label">Posição salva</span>
                <span class="metric-value">${formatTime(cw.position_seconds)}${cw.duration_seconds > 0 ? ` / ${formatTime(cw.duration_seconds)}` : ''}</span>
              </div>
              <div class="metric-box">
                <span class="metric-label">Cursos indexados</span>
                <span class="metric-value">${lib.stats.total_courses}</span>
              </div>
              <div class="metric-box">
                <span class="metric-label">Aulas concluídas</span>
                <span class="metric-value" style="color: var(--secondary)">${lib.stats.completed_lessons}/${lib.stats.total_lessons}</span>
              </div>
            </div>
          </div>
        </section>
      `
      : '';

    app.innerHTML = `
      ${renderHeader()}
      <main class="page-container">
        ${heroMarkup}

        <section class="toolbar" aria-label="Busca e filtros da biblioteca">
          <div class="search-box">
            <span class="search-icon">${icon('search')}</span>
            <input
              id="library-search-input"
              class="search-input"
              type="search"
              value="${esc(state.librarySearch)}"
              placeholder="Buscar cursos, pastas ou última aula assistida..."
              autocomplete="off"
            />
            <span class="kbd-hint">Ctrl+K</span>
          </div>

          <div class="filter-strip-wrap" id="filter-strip-wrap">
            <div class="filter-strip" id="library-filter-strip" role="tablist" aria-label="Filtrar por status">
              ${renderFilterPill('all', 'Todos', lib.stats.total_courses)}
              ${renderFilterPill('in_progress', 'Em andamento', lib.stats.in_progress_courses)}
              ${renderFilterPill('completed', 'Concluídos', lib.stats.completed_courses)}
              ${renderFilterPill('not_started', 'Não iniciados', lib.stats.not_started_courses)}
            </div>
          </div>

          <div class="scan-bar">
            <div class="scan-path truncate">
              <span style="color: var(--primary); display: inline-flex;">${icon('folder', 'icon-sm')}</span>
              <span class="truncate" title="${esc(lib.courses_dir)}">${esc(lib.courses_dir)}</span>
            </div>
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap;">
              <button type="button" class="data-saver-pill ${state.dataSaver ? 'is-on' : ''}" id="btn-data-saver-lib" title="Reduz consumo inicial ao evitar pré-carregamento dos vídeos">
                ${icon('signal', 'icon-sm')}
                <span>Economia: ${state.dataSaver ? 'Ativa' : 'Normal'}${state.transcodeEnabled && getEffectiveQuality() !== 'original' ? ` • ${getQualityMeta(getEffectiveQuality()).shortLabel}` : ''}</span>
              </button>
              <span class="mono">${formatBytes(lib.stats.total_size_bytes)} • ${lib.stats.total_lessons} aulas</span>
              ${renderSyncPill()}
              <span style="color: var(--secondary);">Último scan ${esc(formatRelativeDate(lib.scanned_at) || 'agora')}</span>
            </div>
          </div>

          ${state.transcodeEnabled && isCellularConnection() && getEffectiveQuality() === 'original' && !state.cellularHintDismissed ? `
            <div class="cellular-banner" id="cellular-saver-banner">
              <span>${icon('signal', 'icon-sm')} Conexão móvel detectada. Ative <strong>360p + Economia</strong> neste aparelho para poupar dados sem afetar seu computador.</span>
              <div class="cellular-banner-actions">
                <button type="button" class="btn btn-primary btn-sm" id="btn-enable-360p-banner">Usar 360p</button>
                <button type="button" class="btn btn-ghost btn-sm" id="btn-dismiss-cellular-banner">Dispensar</button>
              </div>
            </div>
          ` : ''}
        </section>

        <section style="display: flex; flex-direction: column; gap: 14px;">
          <div class="section-head">
            <h2 class="section-title">Sua Biblioteca</h2>
            <span class="mono" id="library-courses-count" style="font-size: 0.78rem; color: var(--on-surface-variant);"></span>
          </div>
          <div id="library-courses-container"></div>
        </section>
      </main>
      ${renderFooter()}
    `;

    bindLibraryStaticEvents();
    updateLibraryResults();
    updateFilterStripFades();
  }

  function updateLibraryResults() {
    const lib = state.library;
    if (!lib) return;

    const filtered = getFilteredCourses();
    const countEl = document.getElementById('library-courses-count');
    if (countEl) {
      countEl.textContent = `${filtered.length} ${filtered.length === 1 ? 'curso' : 'cursos'}`;
    }

    document.querySelectorAll('#library-filter-strip [data-filter]').forEach((btn) => {
      const key = btn.getAttribute('data-filter');
      btn.classList.toggle('is-active', key === state.filterStatus);
    });

    const container = document.getElementById('library-courses-container');
    if (!container) return;

    if (lib.courses.length === 0) {
      container.innerHTML = `
        <div class="empty-state">
          <img src="/assets/logo.svg" alt="" width="48" height="48" />
          <h3>Nenhum curso encontrado ainda</h3>
          <p>
            ${lib.courses_dir_exists
          ? `A pasta <code class="mono">${esc(lib.courses_dir)}</code> ainda não possui vídeos suportados (.mp4, .mkv, .webm, .mov, .m4v).`
          : `A pasta configurada <code class="mono">${esc(lib.courses_dir)}</code> ainda não existe ou não foi montada.`}
          </p>
          <pre class="tree-preview">${esc(lib.courses_dir)}/
├── 01 - Nome do Curso/
│   ├── 01 - Módulo Inicial/
│   │   ├── 01 - Primeira Aula.mp4
│   │   ├── 01 - Primeira Aula.srt
│   │   └── 01 - Primeira Aula.pdf
│   └── Apostila_Geral.pdf</pre>
          <button class="btn btn-primary" id="btn-empty-rescan" type="button">
            ${icon('sync', `icon-sm ${state.isScanning ? 'spin' : ''}`)}
            <span>Escanear pasta agora</span>
          </button>
        </div>
      `;
      document.getElementById('btn-empty-rescan')?.addEventListener('click', triggerRescan);
      return;
    }

    if (filtered.length === 0) {
      container.innerHTML = `
        <div class="empty-state">
          <h3>Nenhum curso corresponde ao filtro atual</h3>
          <p>Tente limpar a busca ou selecionar outra categoria de progresso.</p>
          <button class="btn btn-secondary" id="btn-clear-filters" type="button">Mostrar todos os cursos</button>
        </div>
      `;
      document.getElementById('btn-clear-filters')?.addEventListener('click', () => {
        state.filterStatus = 'all';
        state.librarySearch = '';
        const input = document.getElementById('library-search-input');
        if (input) input.value = '';
        updateLibraryResults();
      });
      return;
    }

    container.innerHTML = `<div class="courses-grid">${filtered.map(renderCourseCard).join('')}</div>`;
    bindNavLinks(container);
  }

  function updateFilterStripFades() {
    const wrap = document.getElementById('filter-strip-wrap');
    const strip = document.getElementById('library-filter-strip');
    if (!wrap || !strip) return;
    const maxScroll = strip.scrollWidth - strip.clientWidth;
    wrap.classList.toggle('has-left-fade', strip.scrollLeft > 6);
    wrap.classList.toggle('has-right-fade', maxScroll - strip.scrollLeft > 6);
  }

  function renderFilterPill(key, label, count) {
    const active = state.filterStatus === key ? 'is-active' : '';
    return `
      <button type="button" class="filter-pill ${active}" data-filter="${key}">
        <span>${label}</span>
        <span class="filter-count">${count}</span>
      </button>
    `;
  }

  function renderCourseCard(course) {
    const statusPill =
      course.status === 'completed'
        ? '<span class="pill pill-emerald"><span class="dot dot-emerald"></span>Concluído</span>'
        : course.status === 'in_progress'
          ? '<span class="pill pill-amber"><span class="dot dot-amber"></span>Em andamento</span>'
          : '<span class="pill pill-neutral">Não iniciado</span>';

    const ctaLabel =
      course.status === 'completed'
        ? 'Revisar curso'
        : course.status === 'in_progress'
          ? 'Continuar curso'
          : 'Iniciar curso';

    const targetUrl = course.last_lesson_id
      ? `/course/${encodeURIComponent(course.id)}?lesson=${encodeURIComponent(course.last_lesson_id)}`
      : `/course/${encodeURIComponent(course.id)}`;

    return `
      <article class="course-card">
        <div class="course-card-top">
          <div class="course-card-badges">
            ${statusPill}
            <span class="mono" style="font-size: 0.74rem; color: var(--outline);">${formatBytes(course.total_size_bytes)}</span>
          </div>
          <h3 class="course-card-title">${esc(course.title)}</h3>
          <div class="course-card-meta">
            <span>${course.module_count} ${course.module_count === 1 ? 'módulo' : 'módulos'} • ${course.lesson_count} ${course.lesson_count === 1 ? 'aula' : 'aulas'}</span>
            ${course.last_lesson_title
        ? `<span class="truncate" style="color: var(--primary);">Última: ${esc(course.last_lesson_title)}</span>`
        : `<span class="truncate" style="color: var(--outline);">${course.completed_lessons} de ${course.lesson_count} concluídas</span>`
      }
          </div>
        </div>

        <div class="course-card-progress">
          <div class="course-card-progress-row">
            <span>Progresso</span>
            <span class="mono" style="font-weight: 600; color: ${course.status === 'completed' ? 'var(--secondary)' : 'var(--primary)'};">
              ${course.progress_percent}%
            </span>
          </div>
          <div class="progress-track">
            <div class="progress-fill ${course.status === 'completed' ? 'is-done' : ''}" style="width: ${course.progress_percent}%"></div>
          </div>
          <a href="${targetUrl}" data-nav="${targetUrl}" class="btn btn-secondary" style="margin-top: 8px; width: 100%;">
            <span>${ctaLabel}</span>
            ${icon('forward', 'icon-sm')}
          </a>
        </div>
      </article>
    `;
  }

  function bindLibraryStaticEvents() {
    document.getElementById('btn-rescan-top')?.addEventListener('click', triggerRescan);

    document.getElementById('btn-data-saver-lib')?.addEventListener('click', () => {
      state.dataSaver = !state.dataSaver;
      savePref('sabia_data_saver', state.dataSaver);
      showToast(
        state.dataSaver
          ? 'Economia de dados ativada neste aparelho (preload none).'
          : 'Economia de dados desativada neste aparelho.',
        'info'
      );
      renderLibrary();
    });

    document.getElementById('btn-enable-360p-banner')?.addEventListener('click', () => {
      state.quality = '360p';
      state.dataSaver = true;
      state.cellularHintDismissed = true;
      savePref('sabia_quality', '360p');
      savePref('sabia_data_saver', true);
      savePref('sabia_cellular_hint_dismissed', true);
      showToast('Modo 360p Econômico ativado para este aparelho.', 'success');
      renderLibrary();
    });

    document.getElementById('btn-dismiss-cellular-banner')?.addEventListener('click', () => {
      state.cellularHintDismissed = true;
      savePref('sabia_cellular_hint_dismissed', true);
      document.getElementById('cellular-saver-banner')?.remove();
    });

    const searchInput = document.getElementById('library-search-input');
    searchInput?.addEventListener('input', (e) => {
      state.librarySearch = e.target.value;
      updateLibraryResults();
    });

    const strip = document.getElementById('library-filter-strip');
    strip?.addEventListener('scroll', updateFilterStripFades, { passive: true });
    strip?.querySelectorAll('[data-filter]').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.filterStatus = btn.getAttribute('data-filter') || 'all';
        updateLibraryResults();
      });
    });

    bindNavLinks();
  }

  function bindNavLinks(scope = document) {
    scope.querySelectorAll('[data-nav]').forEach((el) => {
      if (el.dataset.navBound) return;
      el.dataset.navBound = '1';
      el.addEventListener('click', (e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        e.preventDefault();
        const url = el.getAttribute('data-nav');
        if (url) navigate(url);
      });
    });
  }

  function renderCourseWorkspace() {
    const course = state.course;
    const lesson = getActiveLesson();
    if (!course || !lesson) {
      renderFatalError('Este curso não possui aulas disponíveis.');
      return;
    }

    state.activeLessonMeta = {
      id: lesson.id,
      course_id: lesson.course_id,
      module_id: lesson.module_id,
    };
    state.knownDurationSeconds = Number(lesson.duration_seconds) || 0;
    const effectiveQuality = getEffectiveQuality();
    const savedStart = Number(lesson.position_seconds) || 0;
    const hasResumeOffset =
      savedStart > 2 &&
      (state.knownDurationSeconds === 0 || savedStart < state.knownDurationSeconds - 3);
    state.streamOffsetSeconds = isOffsetStreamQuality(effectiveQuality) && hasResumeOffset
      ? savedStart
      : 0;
    state.seekVideoTo = null;
    state.noteTimestamp = lesson.position_seconds || 0;
    state.noteTimestampLocked = false;
    state.lastSavedPos = lesson.position_seconds || 0;
    state.lastSavedAtMs = Date.now();
    state.openPlayerMenu = null;

    const posInfo = getActiveLessonPositionIndex();
    const app = document.getElementById('app');

    app.innerHTML = `
      ${renderHeader({ showBack: true, course })}
      <section class="course-subbar">
        <div class="course-subbar-inner">
          <div style="display: flex; align-items: center; gap: 10px; min-width: 0;">
            <span class="pill pill-neutral truncate">${esc(lesson.module_title)}</span>
            <span class="mono" style="font-size: 0.78rem; color: var(--on-surface-variant);">
              Aula ${posInfo.index} de ${posInfo.total}
            </span>
          </div>
          <div style="display: flex; align-items: center; gap: 12px;">
            ${renderSyncPill()}
            <div class="mono" id="subbar-completion" style="font-size: 0.78rem; color: var(--secondary);">
              ${course.completed_lessons}/${course.lesson_count} concluídas (${course.progress_percent}%)
            </div>
          </div>
        </div>
      </section>

      <main class="workspace-wrap">
        <div class="workspace-grid">
          <section class="workspace-main">
            ${renderPlayerMarkup(lesson)}

            <div class="shortcuts-bar">
              <div class="shortcuts-list">
                <span class="shortcut-item"><kbd>Espaço</kbd>Play/Pause</span>
                <span class="shortcut-item"><kbd>←</kbd><kbd>→</kbd>±5s</span>
                <span class="shortcut-item"><kbd>J</kbd><kbd>L</kbd>±10s</span>
                <span class="shortcut-item"><kbd>M</kbd>Mudo</span>
                <span class="shortcut-item"><kbd>F</kbd>Tela Cheia</span>
                <span class="shortcut-item"><kbd>N</kbd>Nova Nota</span>
              </div>
              ${renderSyncPill()}
            </div>

            <div class="lesson-meta-card" id="lesson-meta-card">
              ${renderLessonMetaInner(lesson, posInfo)}
            </div>

            <button type="button" class="syllabus-quick-bar mobile-only-flex" id="btn-open-drawer-bar">
              <div style="display: flex; align-items: center; gap: 10px; min-width: 0;">
                <span style="color: var(--primary); display: inline-flex;">${icon('list')}</span>
                <div style="min-width: 0;">
                  <div style="font-weight: 600; font-size: 0.88rem;">Ementa do curso</div>
                  <div class="truncate" style="font-size: 0.76rem; color: var(--on-surface-variant);">
                    ${esc(lesson.module_title)} • Aula ${posInfo.index}/${posInfo.total}
                  </div>
                </div>
              </div>
              <span class="pill pill-amber">${course.completed_lessons}/${course.lesson_count}</span>
            </button>

            <div class="tabs-card">
              <div class="tabs-bar">
                <div class="tabs-group" role="tablist">
                  <button type="button" class="tab-btn ${state.activeTab === 'notes' ? 'is-active' : ''}" id="tab-btn-notes" role="tab" aria-selected="${state.activeTab === 'notes'}">
                    ${icon('note', 'icon-sm')}
                    <span>Anotações</span>
                    <span class="filter-count" id="notes-count-badge">${state.notes.length}</span>
                  </button>
                  <button type="button" class="tab-btn ${state.activeTab === 'materials' ? 'is-active' : ''}" id="tab-btn-materials" role="tab" aria-selected="${state.activeTab === 'materials'}">
                    ${icon('file', 'icon-sm')}
                    <span>Materiais</span>
                    <span class="filter-count">${lesson.materials.length}</span>
                  </button>
                </div>
              </div>

              <div id="tab-panel-content"></div>
            </div>
          </section>

          <aside class="desktop-sidebar" id="desktop-syllabus-container"></aside>
        </div>
      </main>
      <div id="drawer-root"></div>
      ${renderFooter()}
    `;

    setupVideoPlayer(lesson);
    renderTabPanel();
    renderSyllabusSidebar();
    bindCourseStaticEvents();
    bindNavLinks();
  }

  function renderPlayerMarkup(lesson) {
    const effectiveQuality = getEffectiveQuality();
    const qMeta = getQualityMeta(effectiveQuality);
    const streamUrl = buildStreamUrl(lesson.id, effectiveQuality, state.streamOffsetSeconds);
    const tracks = lesson.subtitles
      .map(
        (sub, idx) =>
          `<track kind="subtitles" data-base-url="${esc(sub.url)}" src="${esc(buildSubtitleUrl(sub.url, state.streamOffsetSeconds))}" srclang="${esc(sub.lang)}" label="${esc(sub.label)}" ${idx === state.activeSubtitleIndex ? 'default' : ''} />`
      )
      .join('');

    const hasSubs = lesson.subtitles.length > 0;
    const activeSub =
      state.activeSubtitleIndex >= 0 ? lesson.subtitles[state.activeSubtitleIndex] : null;
    const ccLabel = activeSub ? activeSub.label : 'Off';

    const speedPills = SPEEDS.map(
      (s) =>
        `<button type="button" class="speed-pill ${s === state.speed ? 'is-active' : ''}" data-speed="${s}">${s}x</button>`
    ).join('');

    const initialPct =
      lesson.duration_seconds > 0
        ? Math.min(100, (lesson.position_seconds / lesson.duration_seconds) * 100)
        : 0;

    return `
      <div class="player-shell is-paused show-controls ${effectiveQuality === 'audio' ? 'is-audio-mode' : ''}" id="player-shell">
        <video
          id="lesson-video"
          class="player-video"
          src="${esc(streamUrl)}"
          preload="${state.dataSaver ? 'none' : 'metadata'}"
          playsinline
          crossorigin="anonymous"
        >
          ${tracks}
        </video>

        <div class="player-audio-stage" id="player-audio-stage">
          <div class="player-audio-icon">${icon('headphones', 'icon-lg')}</div>
          <div class="player-audio-meta">
            <div class="player-audio-title truncate">${esc(lesson.title)}</div>
            <div class="player-audio-sub">Modo Somente Áudio • AAC 64k (~30 MB/h)</div>
          </div>
        </div>

        <div class="player-top-hud">
          <div class="player-badge">
            <span class="dot dot-amber"></span>
            <span class="truncate">${esc(lesson.title)}</span>
          </div>
          <div class="player-hud-actions">
            ${hasSubs ? `
              <button type="button" class="player-hud-btn ${activeSub ? 'is-active' : ''}" id="btn-cc-menu-mobile" aria-label="Legendas">
                ${icon('cc', 'icon-sm')}
                <span>${esc(ccLabel)}</span>
              </button>
            ` : ''}
            <button type="button" class="player-hud-btn ${effectiveQuality !== 'original' || state.dataSaver ? 'is-saver' : ''}" id="btn-quality-menu" aria-label="Qualidade e economia de dados">
              ${icon(effectiveQuality === 'audio' ? 'headphones' : 'sliders', 'icon-sm')}
              <span>${esc(state.transcodeEnabled ? qMeta.shortLabel : (state.dataSaver ? 'Eco' : 'Qual.'))}</span>
            </button>
            <button type="button" class="player-hud-btn" id="btn-speed-menu" aria-label="Velocidade de reprodução">
              <span>${state.speed}x</span>
            </button>
          </div>
        </div>

        <button type="button" class="player-center-btn" id="btn-play-center" aria-label="Reproduzir ou pausar">
          ${icon('play', 'icon-lg')}
        </button>

        <div class="player-seek-flash" id="player-seek-flash" aria-hidden="true"></div>
        <div id="player-popover-host"></div>

        <div class="player-controls" id="player-controls">
          <div class="scrubber-wrap" id="scrubber-wrap" role="slider" aria-label="Linha do tempo do vídeo" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(initialPct)}">
            <div class="scrubber-preview" id="scrubber-preview">00:00</div>
            <div class="scrubber-rail">
              <div class="scrubber-buffer" id="scrubber-buffer" style="width: 0%;"></div>
              <div class="scrubber-fill" id="scrubber-fill" style="width: ${initialPct}%;"></div>
              <div id="scrubber-markers"></div>
              <div class="scrubber-knob" id="scrubber-knob" style="left: ${initialPct}%;"></div>
            </div>
          </div>

          <div class="controls-row">
            <div class="controls-group">
              <button type="button" class="ctrl-btn" id="btn-play-toggle" title="Play/Pause (Espaço)" aria-label="Reproduzir ou pausar">
                ${icon('play')}
              </button>
              <button type="button" class="ctrl-btn ctrl-btn-skip" id="btn-seek-back" title="Voltar 10s (J)" aria-label="Voltar 10 segundos">
                ${icon('skipBack', 'icon-sm')}
                <span class="skip-label">10s</span>
              </button>
              <button type="button" class="ctrl-btn ctrl-btn-skip" id="btn-seek-fwd" title="Avançar 10s (L)" aria-label="Avançar 10 segundos">
                <span class="skip-label">10s</span>
                ${icon('skipFwd', 'icon-sm')}
              </button>
              <div class="time-readout">
                <span id="time-current" style="color: var(--primary)">${formatTime(lesson.position_seconds)}</span>
                <span style="color: var(--outline);"> / </span>
                <span id="time-duration" style="color: var(--on-surface-variant)">${formatTime(lesson.duration_seconds)}</span>
              </div>
              <div class="volume-wrap">
                <button type="button" class="ctrl-btn" id="btn-mute-toggle" title="Mudo (M)" aria-label="Silenciar áudio">
                  ${icon(state.muted || state.volume === 0 ? 'mute' : 'volume')}
                </button>
                <input
                  type="range"
                  id="volume-slider"
                  class="volume-slider"
                  min="0"
                  max="1"
                  step="0.05"
                  value="${state.muted ? 0 : state.volume}"
                  aria-label="Volume"
                />
              </div>
            </div>

            <div class="controls-group">
              <div class="speed-pills" role="group" aria-label="Velocidade de reprodução">
                ${speedPills}
              </div>
              ${hasSubs ? `
                <button type="button" class="ctrl-btn desktop-cc-btn ${activeSub ? 'is-active' : ''}" id="btn-cc-menu-desktop" title="Legendas" aria-label="Selecionar legendas">
                  ${icon('cc')}
                  <span class="mono" style="font-size: 0.72rem;">${esc(ccLabel)}</span>
                </button>
              ` : ''}
              <button type="button" class="ctrl-btn desktop-quality-btn ${effectiveQuality !== 'original' || state.dataSaver ? 'is-active' : ''}" id="btn-quality-menu-desktop" title="Qualidade e economia de dados" aria-label="Qualidade e economia de dados">
                ${icon(effectiveQuality === 'audio' ? 'headphones' : 'sliders', 'icon-sm')}
                <span class="mono" style="font-size: 0.72rem;">${esc(state.transcodeEnabled ? qMeta.shortLabel : (state.dataSaver ? 'Eco' : 'Orig'))}</span>
              </button>
              <button type="button" class="ctrl-btn" id="btn-fullscreen" title="Tela cheia (F)" aria-label="Tela cheia">
                ${icon('fullscreen')}
              </button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  function renderLessonMetaInner(lesson, posInfo) {
    const completeBtnClass = lesson.completed ? 'btn btn-completed btn-sm' : 'btn btn-secondary btn-sm';
    const completeLabel = lesson.completed ? 'Concluída' : 'Marcar concluída';
    const primaryCtaLabel = lesson.next_lesson_id
      ? 'Concluir aula e ir para a próxima'
      : 'Concluir última aula do curso';

    return `
      <div class="lesson-meta-top">
        <div class="lesson-kicker">
          <div class="lesson-kicker-left">
            <span>${esc(lesson.module_title)}</span>
            <span>•</span>
            <span class="mono" style="color: var(--primary);">Aula ${posInfo.index} de ${posInfo.total}</span>
            ${lesson.completed ? '<span class="pill pill-emerald">Concluída</span>' : ''}
          </div>
          <span class="mobile-only-flex">${renderSyncPill()}</span>
        </div>
        <h1 class="lesson-title">${esc(lesson.title)}</h1>
        <div style="display: flex; flex-wrap: wrap; gap: 8px; font-size: 0.78rem; color: var(--on-surface-variant);">
          <span class="pill pill-neutral mono">${esc(lesson.filename)}</span>
          <span class="pill pill-neutral mono">${formatBytes(lesson.size_bytes)}</span>
          ${lesson.subtitles.length > 0 ? `<span class="pill pill-neutral">${lesson.subtitles.length} legenda(s)</span>` : ''}
        </div>
      </div>

      <div class="lesson-actions">
        <div class="lesson-actions-primary">
          <button type="button" class="btn btn-primary" id="btn-complete-and-next">
            ${icon('check', 'icon-sm')}
            <span>${primaryCtaLabel}</span>
            ${lesson.next_lesson_id ? icon('forward', 'icon-sm') : ''}
          </button>
        </div>

        <div class="lesson-actions-nav">
          <button type="button" class="btn btn-secondary btn-sm" id="btn-prev-lesson" ${!lesson.prev_lesson_id ? 'disabled' : ''}>
            ${icon('back', 'icon-sm')}
            <span>Anterior</span>
          </button>
          <button type="button" class="btn btn-secondary btn-sm" id="btn-next-lesson" ${!lesson.next_lesson_id ? 'disabled' : ''}>
            <span>Próxima</span>
            ${icon('forward', 'icon-sm')}
          </button>
        </div>

        <div class="lesson-actions-toggles">
          <button type="button" class="${completeBtnClass}" id="btn-toggle-complete">
            ${icon('checkCircle', 'icon-sm')}
            <span>${completeLabel}</span>
          </button>
          <button type="button" class="btn btn-secondary btn-sm" id="btn-autoplay-toggle">
            <span>Autoplay: ${state.autoplay ? 'Ligado' : 'Desligado'}</span>
          </button>
        </div>
      </div>
    `;
  }

  function setupVideoPlayer(lesson) {
    const shell = document.getElementById('player-shell');
    const video = document.getElementById('lesson-video');
    if (!shell || !video) return;

    video.defaultPlaybackRate = state.speed;
    video.playbackRate = state.speed;
    video.volume = state.volume;
    video.muted = state.muted;

    let initialResumePending = !isOffsetStreamQuality(getEffectiveQuality());
    let pendingRestoreTime = null;
    let isScrubbing = false;
    let pendingScrubTarget = null;
    let probingLessonId = null;

    const ensureLessonMediaProbed = async () => {
      if (!state.transcodeEnabled || state.knownDurationSeconds > 0 || probingLessonId === lesson.id) {
        return;
      }
      probingLessonId = lesson.id;
      try {
        const info = await api(`/lessons/${encodeURIComponent(lesson.id)}/media`);
        if (state.activeLessonId === lesson.id && Number(info?.duration_seconds) > 0) {
          state.knownDurationSeconds = Number(info.duration_seconds);
          const durEl = document.getElementById('time-duration');
          if (durEl) durEl.textContent = formatTime(state.knownDurationSeconds);
          updatePlayerTimeUI();
          renderScrubberNoteMarkers();
        }
      } catch {
        // Ignore probe failures and rely on native duration once available
      }
    };

    if (isOffsetStreamQuality(getEffectiveQuality()) && state.knownDurationSeconds <= 0) {
      ensureLessonMediaProbed();
    }

    const syncSubtitleTracksOffset = (offsetSeconds) => {
      const tracks = video.querySelectorAll('track');
      tracks.forEach((el) => {
        const base = el.getAttribute('data-base-url');
        if (!base) return;
        const nextSrc = buildSubtitleUrl(base, offsetSeconds);
        if (el.getAttribute('src') !== nextSrc) {
          el.setAttribute('src', nextSrc);
        }
      });
    };

    const syncQualityButtonsUI = () => {
      const q = getEffectiveQuality();
      const qMeta = getQualityMeta(q);
      const isSaverOrTranscoded = q !== 'original' || state.dataSaver;
      shell.classList.toggle('is-audio-mode', q === 'audio');
      video.preload = state.dataSaver ? 'none' : 'metadata';

      const mob = document.getElementById('btn-quality-menu');
      if (mob) {
        mob.classList.toggle('is-saver', isSaverOrTranscoded);
        mob.innerHTML = `${icon(q === 'audio' ? 'headphones' : 'sliders', 'icon-sm')}<span>${esc(state.transcodeEnabled ? qMeta.shortLabel : (state.dataSaver ? 'Eco' : 'Qual.'))}</span>`;
      }
      const desk = document.getElementById('btn-quality-menu-desktop');
      if (desk) {
        desk.classList.toggle('is-active', isSaverOrTranscoded);
        desk.innerHTML = `${icon(q === 'audio' ? 'headphones' : 'sliders', 'icon-sm')}<span class="mono" style="font-size: 0.72rem;">${esc(state.transcodeEnabled ? qMeta.shortLabel : (state.dataSaver ? 'Eco' : 'Orig'))}</span>`;
      }
    };

    const isTargetBufferedInCurrentStream = (localTarget) => {
      if (localTarget < 0 || !video.buffered) return false;
      for (let i = 0; i < video.buffered.length; i += 1) {
        const start = video.buffered.start(i);
        const end = video.buffered.end(i);
        if (localTarget >= start && localTarget <= end - 0.15) {
          return true;
        }
      }
      return false;
    };

    const seekToEffectiveTime = (targetSeconds, { autoPlay = false } = {}) => {
      const dur = getEffectiveDuration(video, lesson);
      const rawTarget = Math.max(0, Number(targetSeconds) || 0);
      const clamped = dur > 0 ? Math.min(dur - 0.25, rawTarget) : rawTarget;
      const q = getEffectiveQuality();

      if (!isOffsetStreamQuality(q)) {
        video.currentTime = clamped;
        updatePlayerTimeUI();
        if (autoPlay) video.play().catch(() => undefined);
        return;
      }

      const localTarget = clamped - state.streamOffsetSeconds;
      if (isTargetBufferedInCurrentStream(localTarget)) {
        video.currentTime = localTarget;
        updatePlayerTimeUI();
        if (autoPlay) video.play().catch(() => undefined);
        return;
      }

      initialResumePending = false;
      pendingRestoreTime = null;
      const shouldPlay = autoPlay || !video.paused;
      state.streamOffsetSeconds = clamped;
      syncSubtitleTracksOffset(clamped);
      video.src = buildStreamUrl(lesson.id, q, clamped);
      video.load();
      updatePlayerTimeUI();
      if (shouldPlay) {
        video.play().catch(() => undefined);
      }
    };

    state.seekVideoTo = seekToEffectiveTime;

    const switchPlaybackQuality = (nextQuality) => {
      if (!state.transcodeEnabled && nextQuality !== 'original') {
        showToast('Transcodificação indisponível porque o ffmpeg não foi detectado no servidor.', 'error');
        return;
      }
      const prevQuality = getEffectiveQuality();
      if (prevQuality === nextQuality) return;

      const currentPos = getCurrentEffectiveTime(video) || (Number(lesson.position_seconds) || 0);
      const wasPlaying = !video.paused;

      state.quality = nextQuality;
      savePref('sabia_quality', nextQuality);
      syncQualityButtonsUI();

      initialResumePending = false;
      if (isOffsetStreamQuality(nextQuality)) {
        ensureLessonMediaProbed();
        pendingRestoreTime = null;
        state.streamOffsetSeconds = currentPos;
        syncSubtitleTracksOffset(currentPos);
        video.src = buildStreamUrl(lesson.id, nextQuality, currentPos);
        video.load();
        if (wasPlaying) video.play().catch(() => undefined);
      } else {
        state.streamOffsetSeconds = 0;
        pendingRestoreTime = currentPos > 0.5 ? currentPos : null;
        syncSubtitleTracksOffset(0);
        video.src = buildStreamUrl(lesson.id, nextQuality, 0);
        video.load();
        if (wasPlaying) video.play().catch(() => undefined);
      }

      const meta = getQualityMeta(nextQuality);
      showToast(`Qualidade alterada para ${meta.label}.`, 'info');
    };

    const syncTracksVisibility = () => {
      const tracks = video.textTracks;
      if (!tracks) return;
      for (let i = 0; i < tracks.length; i += 1) {
        tracks[i].mode = i === state.activeSubtitleIndex ? 'showing' : 'hidden';
      }
      const activeSub =
        state.activeSubtitleIndex >= 0 ? lesson.subtitles[state.activeSubtitleIndex] : null;
      const label = activeSub ? activeSub.label : 'Off';
      const mob = document.getElementById('btn-cc-menu-mobile');
      if (mob) {
        mob.classList.toggle('is-active', Boolean(activeSub));
        const span = mob.querySelector('span');
        if (span) span.textContent = label;
      }
      const desk = document.getElementById('btn-cc-menu-desktop');
      if (desk) {
        desk.classList.toggle('is-active', Boolean(activeSub));
        const span = desk.querySelector('span');
        if (span) span.textContent = label;
      }
    };

    const renderPlayerPopover = () => {
      const host = document.getElementById('player-popover-host');
      if (!host) return;
      if (!state.openPlayerMenu) {
        host.innerHTML = '';
        return;
      }

      if (state.openPlayerMenu === 'speed') {
        host.innerHTML = `
          <div class="player-popover player-popover-speed" role="menu" aria-label="Velocidade de reprodução">
            <div class="player-popover-title">Velocidade</div>
            <div class="player-popover-speed-grid">
              ${SPEEDS.map((s) => `
                <button type="button" class="player-popover-speed-pill ${s === state.speed ? 'is-active' : ''}" data-pick-speed="${s}" role="menuitemradio" aria-checked="${s === state.speed}">
                  ${s}x
                </button>
              `).join('')}
            </div>
          </div>
        `;
        host.querySelectorAll('[data-pick-speed]').forEach((btn) => {
          btn.addEventListener('click', (e) => {
            e.stopPropagation();
            setSpeed(Number(btn.getAttribute('data-pick-speed')));
            state.openPlayerMenu = null;
            renderPlayerPopover();
            bumpControlsVisibility(1800);
          });
        });
      } else if (state.openPlayerMenu === 'quality') {
        const effectiveQ = getEffectiveQuality();
        host.innerHTML = `
          <div class="player-popover player-popover-quality" role="menu" aria-label="Qualidade e economia de dados">
            <div class="player-popover-title">Qualidade do Vídeo</div>
            ${QUALITIES.map((q) => {
              const disabled = !state.transcodeEnabled && q.id !== 'original';
              const active = effectiveQ === q.id;
              return `
                <button
                  type="button"
                  class="player-quality-item ${active ? 'is-active' : ''}"
                  data-pick-quality="${q.id}"
                  ${disabled ? 'disabled' : ''}
                  role="menuitemradio"
                  aria-checked="${active}"
                >
                  <div class="player-quality-info">
                    <span>${esc(q.label)}</span>
                    <span class="player-quality-sub">${esc(disabled ? 'Requer ffmpeg no servidor' : q.desc)}</span>
                  </div>
                  <span class="player-quality-est">${esc(q.est)}</span>
                </button>
              `;
            }).join('')}
            <div class="player-popover-sep"></div>
            <button type="button" class="player-saver-toggle ${state.dataSaver ? 'is-on' : ''}" id="btn-popover-data-saver" role="menuitemcheckbox" aria-checked="${state.dataSaver}">
              <span>Economia de dados (sem pré-carregar)</span>
              <span class="mono">${state.dataSaver ? 'ON' : 'OFF'}</span>
            </button>
          </div>
        `;
        host.querySelectorAll('[data-pick-quality]').forEach((btn) => {
          btn.addEventListener('click', (e) => {
            e.stopPropagation();
            const picked = btn.getAttribute('data-pick-quality');
            state.openPlayerMenu = null;
            renderPlayerPopover();
            if (picked) switchPlaybackQuality(picked);
            bumpControlsVisibility(1800);
          });
        });
        host.querySelector('#btn-popover-data-saver')?.addEventListener('click', (e) => {
          e.stopPropagation();
          state.dataSaver = !state.dataSaver;
          savePref('sabia_data_saver', state.dataSaver);
          syncQualityButtonsUI();
          renderPlayerPopover();
          showToast(
            state.dataSaver
              ? 'Economia de dados ativada (preload none).'
              : 'Economia de dados desativada.',
            'info'
          );
          bumpControlsVisibility(2200);
        });
      } else if (state.openPlayerMenu === 'cc') {
        host.innerHTML = `
          <div class="player-popover" role="menu" aria-label="Selecionar legenda">
            <div class="player-popover-title">Legendas</div>
            <button type="button" class="player-popover-item ${state.activeSubtitleIndex === -1 ? 'is-active' : ''}" data-pick-cc="-1" role="menuitemradio" aria-checked="${state.activeSubtitleIndex === -1}">
              <span>Desativadas</span>
              ${state.activeSubtitleIndex === -1 ? icon('check', 'icon-sm') : ''}
            </button>
            ${lesson.subtitles
            .map(
              (sub, idx) => `
              <button type="button" class="player-popover-item ${state.activeSubtitleIndex === idx ? 'is-active' : ''}" data-pick-cc="${idx}" role="menuitemradio" aria-checked="${state.activeSubtitleIndex === idx}">
                <span class="truncate">${esc(sub.label)}</span>
                ${state.activeSubtitleIndex === idx ? icon('check', 'icon-sm') : ''}
              </button>
            `
            )
            .join('')}
          </div>
        `;
        host.querySelectorAll('[data-pick-cc]').forEach((btn) => {
          btn.addEventListener('click', (e) => {
            e.stopPropagation();
            state.activeSubtitleIndex = Number(btn.getAttribute('data-pick-cc'));
            syncTracksVisibility();
            state.openPlayerMenu = null;
            renderPlayerPopover();
            bumpControlsVisibility(1800);
          });
        });
      }
    };

    const closePlayerMenu = () => {
      if (state.openPlayerMenu) {
        state.openPlayerMenu = null;
        renderPlayerPopover();
      }
    };

    const flashSeekFeedback = (label) => {
      const flash = document.getElementById('player-seek-flash');
      if (!flash) return;
      flash.textContent = label;
      flash.classList.add('is-visible');
      clearTimeout(state.seekFlashTimer);
      state.seekFlashTimer = setTimeout(() => {
        flash.classList.remove('is-visible');
      }, 650);
    };

    video.addEventListener('loadedmetadata', () => {
      video.defaultPlaybackRate = state.speed;
      video.playbackRate = state.speed;
      syncTracksVisibility();
      if (!isOffsetStreamQuality(getEffectiveQuality()) && Number.isFinite(video.duration) && video.duration > 0) {
        state.knownDurationSeconds = video.duration;
      }
      const dur = getEffectiveDuration(video, lesson);
      const durEl = document.getElementById('time-duration');
      if (durEl && dur > 0) durEl.textContent = formatTime(dur);

      if (pendingRestoreTime !== null) {
        const restore = pendingRestoreTime;
        pendingRestoreTime = null;
        if (dur === 0 || restore < dur - 0.5) {
          video.currentTime = restore;
        }
      } else if (initialResumePending) {
        initialResumePending = false;
        const savedPos = Number(lesson.position_seconds) || 0;
        if (savedPos > 2 && (dur === 0 || savedPos < dur - 3)) {
          video.currentTime = savedPos;
        }
      }
      updatePlayerTimeUI();
      renderScrubberNoteMarkers();
    });

    const hideControlsNow = () => {
      clearTimeout(state.controlsHideTimer);
      if (!video.paused && !state.openPlayerMenu && !isScrubbing) {
        shell.classList.remove('show-controls');
      }
    };

    const bumpControlsVisibility = (delayMs = 2200) => {
      shell.classList.add('show-controls');
      clearTimeout(state.controlsHideTimer);
      if (!video.paused) {
        state.controlsHideTimer = setTimeout(() => {
          hideControlsNow();
        }, delayMs);
      }
    };

    const togglePlay = () => {
      closePlayerMenu();
      if (video.paused) {
        video.play().catch(() => undefined);
      } else {
        video.pause();
      }
    };

    // Predictable pointer handling: mouse click toggles Play/Pause; touch single-tap toggles HUD, double-tap seeks/toggles.
    let lastTouchTapTime = 0;
    let singleTapTimer = null;
    const handleStagePointerUp = (e) => {
      if (state.openPlayerMenu) {
        closePlayerMenu();
        bumpControlsVisibility(1800);
        return;
      }
      if (e.pointerType === 'mouse') {
        shell.classList.remove('is-touch-hud');
        togglePlay();
        return;
      }

      shell.classList.add('is-touch-hud');
      const now = Date.now();
      const rect = shell.getBoundingClientRect();
      const relX = (e.clientX - rect.left) / Math.max(1, rect.width);

      if (now - lastTouchTapTime < 280) {
        clearTimeout(singleTapTimer);
        lastTouchTapTime = 0;
        const cur = getCurrentEffectiveTime(video);
        if (relX < 0.33) {
          seekToEffectiveTime(Math.max(0, cur - 10));
          flashSeekFeedback('−10s');
          bumpControlsVisibility(1800);
        } else if (relX > 0.67) {
          seekToEffectiveTime(cur + 10);
          flashSeekFeedback('+10s');
          bumpControlsVisibility(1800);
        } else {
          togglePlay();
          flashSeekFeedback(video.paused ? 'Pausado' : 'Reproduzindo');
        }
      } else {
        lastTouchTapTime = now;
        clearTimeout(singleTapTimer);
        singleTapTimer = setTimeout(() => {
          if (shell.classList.contains('show-controls') && !video.paused) {
            hideControlsNow();
          } else {
            bumpControlsVisibility(2400);
          }
        }, 240);
      }
    };
    video.addEventListener('pointerup', handleStagePointerUp);
    document.getElementById('player-audio-stage')?.addEventListener('pointerup', handleStagePointerUp);

    shell.addEventListener('pointermove', (e) => {
      if (e.pointerType === 'mouse') {
        shell.classList.remove('is-touch-hud');
        bumpControlsVisibility(2200);
      }
    });
    shell.addEventListener('mouseleave', () => {
      hideControlsNow();
    });
    document.getElementById('player-popover-host')?.addEventListener('pointerdown', (e) => e.stopPropagation());
    document.getElementById('player-controls')?.addEventListener('pointerdown', (e) => e.stopPropagation());
    document.getElementById('btn-play-center')?.addEventListener('click', (e) => {
      e.stopPropagation();
      if (e.pointerType !== 'mouse') shell.classList.add('is-touch-hud');
      togglePlay();
    });
    document.getElementById('btn-play-toggle')?.addEventListener('click', (e) => {
      e.stopPropagation();
      togglePlay();
    });

    document.getElementById('btn-seek-back')?.addEventListener('click', (e) => {
      e.stopPropagation();
      seekToEffectiveTime(Math.max(0, getCurrentEffectiveTime(video) - 10));
      bumpControlsVisibility(2000);
    });
    document.getElementById('btn-seek-fwd')?.addEventListener('click', (e) => {
      e.stopPropagation();
      seekToEffectiveTime(getCurrentEffectiveTime(video) + 10);
      bumpControlsVisibility(2000);
    });

    video.addEventListener('play', () => {
      shell.classList.add('is-playing');
      shell.classList.remove('is-paused');
      if (document.activeElement && shell.contains(document.activeElement)) {
        document.activeElement.blur();
      }
      const btn = document.getElementById('btn-play-toggle');
      const center = document.getElementById('btn-play-center');
      if (btn) btn.innerHTML = icon('pause');
      if (center) center.innerHTML = icon('pause', 'icon-lg');
      bumpControlsVisibility(1600);
    });

    video.addEventListener('pause', () => {
      shell.classList.remove('is-playing');
      shell.classList.add('is-paused');
      shell.classList.add('show-controls');
      clearTimeout(state.controlsHideTimer);
      const btn = document.getElementById('btn-play-toggle');
      const center = document.getElementById('btn-play-center');
      if (btn) btn.innerHTML = icon('play');
      if (center) center.innerHTML = icon('play', 'icon-lg');
      flushVideoProgress(false);
    });

    video.addEventListener('seeked', () => {
      updatePlayerTimeUI();
      flushVideoProgress(false);
    });

    video.addEventListener('progress', updateBufferedUI);

    video.addEventListener('timeupdate', () => {
      if (!isScrubbing) updatePlayerTimeUI();
      const effectiveNow = getCurrentEffectiveTime(video);
      if (!state.noteTimestampLocked) {
        const textarea = document.getElementById('new-note-content');
        if (!textarea || textarea.value.trim() === '') {
          state.noteTimestamp = effectiveNow;
          const label = document.getElementById('composer-time-badge');
          if (label) label.textContent = formatTime(state.noteTimestamp);
        }
      }
      highlightCurrentNotes(effectiveNow);
      if (Date.now() - state.lastSavedAtMs >= 5000) {
        flushVideoProgress(false);
      }
    });

    video.addEventListener('ended', async () => {
      await handleCompleteLesson(state.autoplay && Boolean(lesson.next_lesson_id));
    });

    // Scrubber drag/hover with time preview + touch marker handling
    const scrubber = document.getElementById('scrubber-wrap');
    const previewEl = document.getElementById('scrubber-preview');
    if (scrubber) {
      const updatePreviewAt = (clientX) => {
        const dur = getEffectiveDuration(video, lesson);
        if (!previewEl || dur <= 0) return;
        const rect = scrubber.getBoundingClientRect();
        const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
        const sec = ratio * dur;
        const clampedPct = Math.min(92, Math.max(8, ratio * 100));
        const nearbyNote = state.notes.find((n) => Math.abs(n.timestamp_seconds - sec) <= Math.max(2.5, dur * 0.012));
        previewEl.textContent = nearbyNote
          ? `${formatTime(sec)} • ${nearbyNote.content.slice(0, 28)}`
          : formatTime(sec);
        previewEl.style.left = `${clampedPct}%`;
        previewEl.classList.add('is-visible');
      };

      const seekFromEvent = (clientX, commitOffsetSeek = false) => {
        const dur = getEffectiveDuration(video, lesson);
        if (dur <= 0) return;
        const rect = scrubber.getBoundingClientRect();
        const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
        const target = ratio * dur;
        pendingScrubTarget = target;

        if (!isOffsetStreamQuality(getEffectiveQuality())) {
          video.currentTime = target;
          updatePlayerTimeUI();
        } else {
          const pct = ratio * 100;
          const curEl = document.getElementById('time-current');
          if (curEl) curEl.textContent = formatTime(target);
          const fill = document.getElementById('scrubber-fill');
          if (fill) fill.style.width = `${pct}%`;
          const knob = document.getElementById('scrubber-knob');
          if (knob) knob.style.left = `${pct}%`;
          if (commitOffsetSeek) {
            seekToEffectiveTime(target, { autoPlay: !video.paused });
          }
        }
        updatePreviewAt(clientX);
      };

      const stopDragging = () => {
        if (!isScrubbing) return;
        isScrubbing = false;
        scrubber.classList.remove('is-scrubbing');
        previewEl?.classList.remove('is-visible');
        if (isOffsetStreamQuality(getEffectiveQuality()) && pendingScrubTarget !== null) {
          const target = pendingScrubTarget;
          pendingScrubTarget = null;
          seekToEffectiveTime(target, { autoPlay: !video.paused });
        } else {
          pendingScrubTarget = null;
        }
        bumpControlsVisibility(1800);
      };

      scrubber.addEventListener('pointerdown', (e) => {
        if (e.target.closest('.note-marker')) return;
        e.stopPropagation();
        isScrubbing = true;
        pendingScrubTarget = null;
        scrubber.classList.add('is-scrubbing');
        scrubber.setPointerCapture(e.pointerId);
        seekFromEvent(e.clientX, false);
        bumpControlsVisibility(2400);
      });
      scrubber.addEventListener('pointermove', (e) => {
        if (isScrubbing) {
          seekFromEvent(e.clientX, false);
        } else if (e.pointerType === 'mouse') {
          updatePreviewAt(e.clientX);
        }
      });
      scrubber.addEventListener('pointerleave', () => {
        if (!isScrubbing) previewEl?.classList.remove('is-visible');
      });
      scrubber.addEventListener('pointerup', stopDragging);
      scrubber.addEventListener('pointercancel', stopDragging);
      scrubber.addEventListener('lostpointercapture', stopDragging);
    }

    // Volume
    const volSlider = document.getElementById('volume-slider');
    const muteBtn = document.getElementById('btn-mute-toggle');
    const refreshVolumeUI = () => {
      if (muteBtn) muteBtn.innerHTML = icon(video.muted || video.volume === 0 ? 'mute' : 'volume');
      if (volSlider) volSlider.value = video.muted ? '0' : String(video.volume);
    };
    muteBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      video.muted = !video.muted;
      state.muted = video.muted;
      savePref('sabia_muted', state.muted);
      refreshVolumeUI();
    });
    volSlider?.addEventListener('input', (e) => {
      const val = Number(e.target.value);
      video.volume = val;
      video.muted = val === 0;
      state.volume = val;
      state.muted = video.muted;
      savePref('sabia_volume', val);
      savePref('sabia_muted', state.muted);
      refreshVolumeUI();
    });

    // Speed
    const setSpeed = (nextSpeed) => {
      state.speed = nextSpeed;
      video.defaultPlaybackRate = nextSpeed;
      video.playbackRate = nextSpeed;
      savePref('sabia_speed', nextSpeed);
      document.querySelectorAll('.speed-pill').forEach((btn) => {
        btn.classList.toggle('is-active', Number(btn.getAttribute('data-speed')) === nextSpeed);
      });
      const mob = document.getElementById('btn-speed-menu');
      if (mob) {
        const span = mob.querySelector('span');
        if (span) span.textContent = `${nextSpeed}x`;
      }
    };
    document.querySelectorAll('.speed-pill').forEach((btn) => {
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        setSpeed(Number(btn.getAttribute('data-speed')));
      });
    });
    document.getElementById('btn-speed-menu')?.addEventListener('click', (e) => {
      e.stopPropagation();
      state.openPlayerMenu = state.openPlayerMenu === 'speed' ? null : 'speed';
      renderPlayerPopover();
      bumpControlsVisibility();
    });

    const handleQualityTrigger = (e) => {
      e.stopPropagation();
      state.openPlayerMenu = state.openPlayerMenu === 'quality' ? null : 'quality';
      renderPlayerPopover();
      bumpControlsVisibility();
    };
    document.getElementById('btn-quality-menu')?.addEventListener('click', handleQualityTrigger);
    document.getElementById('btn-quality-menu-desktop')?.addEventListener('click', handleQualityTrigger);

    // CC toggle / multi-track selector
    const handleCcTrigger = (e) => {
      e.stopPropagation();
      if (lesson.subtitles.length <= 1) {
        state.activeSubtitleIndex = state.activeSubtitleIndex === -1 ? 0 : -1;
        syncTracksVisibility();
        closePlayerMenu();
      } else {
        state.openPlayerMenu = state.openPlayerMenu === 'cc' ? null : 'cc';
        renderPlayerPopover();
      }
      bumpControlsVisibility();
    };
    document.getElementById('btn-cc-menu-mobile')?.addEventListener('click', handleCcTrigger);
    document.getElementById('btn-cc-menu-desktop')?.addEventListener('click', handleCcTrigger);

    // Fullscreen + auto-landscape rotation on mobile
    const fsBtn = document.getElementById('btn-fullscreen');
    const isLikelyMobile = () =>
      window.matchMedia('(pointer: coarse)').matches ||
      Math.min(window.innerWidth, window.innerHeight) < 900;

    fsBtn?.addEventListener('click', async (e) => {
      e.stopPropagation();
      closePlayerMenu();
      const fsEl = document.fullscreenElement || document.webkitFullscreenElement;
      if (fsEl) {
        try {
          if (document.exitFullscreen) {
            await document.exitFullscreen();
          } else if (document.webkitExitFullscreen) {
            document.webkitExitFullscreen();
          }
        } catch {
          // ignore exit failure
        }
        try {
          screen.orientation?.unlock?.();
        } catch {
          // ignore unlock failure
        }
        return;
      }

      if (shell.requestFullscreen) {
        try {
          await shell.requestFullscreen();
          if (isLikelyMobile()) {
            await screen.orientation?.lock?.('landscape');
          }
        } catch {
          // ignore if browser blocks orientation lock
        }
      } else if (shell.webkitRequestFullscreen) {
        shell.webkitRequestFullscreen();
      } else if (typeof video.webkitEnterFullscreen === 'function') {
        video.webkitEnterFullscreen();
      }
    });

    renderScrubberNoteMarkers();
  }

  function updateBufferedUI() {
    const video = document.getElementById('lesson-video');
    const bar = document.getElementById('scrubber-buffer');
    const duration = getEffectiveDuration(video, getActiveLesson());
    if (!video || !bar || duration <= 0) return;
    if (video.buffered.length > 0) {
      const end =
        (isOffsetStreamQuality(getEffectiveQuality()) ? state.streamOffsetSeconds : 0) +
        video.buffered.end(video.buffered.length - 1);
      bar.style.width = `${Math.min(100, (end / duration) * 100)}%`;
    }
  }

  function updatePlayerTimeUI() {
    const video = document.getElementById('lesson-video');
    if (!video) return;
    const current = getCurrentEffectiveTime(video);
    const duration = getEffectiveDuration(video, getActiveLesson());
    const pct = duration > 0 ? Math.min(100, (current / duration) * 100) : 0;

    const curEl = document.getElementById('time-current');
    if (curEl) curEl.textContent = formatTime(current);
    const durEl = document.getElementById('time-duration');
    if (durEl && duration > 0) durEl.textContent = formatTime(duration);
    const fill = document.getElementById('scrubber-fill');
    if (fill) fill.style.width = `${pct}%`;
    const knob = document.getElementById('scrubber-knob');
    if (knob) knob.style.left = `${pct}%`;
    const wrap = document.getElementById('scrubber-wrap');
    if (wrap) wrap.setAttribute('aria-valuenow', String(Math.round(pct)));
  }

  function renderScrubberNoteMarkers() {
    const container = document.getElementById('scrubber-markers');
    const video = document.getElementById('lesson-video');
    if (!container || !video) return;
    const dur = getEffectiveDuration(video, getActiveLesson());
    if (dur === 0) {
      container.innerHTML = '';
      return;
    }

    container.innerHTML = state.notes
      .map((note) => {
        const pct = Math.min(99.5, Math.max(0.5, (note.timestamp_seconds / dur) * 100));
        return `<button type="button" class="note-marker" style="left: ${pct}%;" data-seek="${note.timestamp_seconds}" title="[${formatTime(note.timestamp_seconds)}] ${esc(note.content.slice(0, 60))}"></button>`;
      })
      .join('');

    container.querySelectorAll('[data-seek]').forEach((marker) => {
      marker.addEventListener('click', (e) => {
        e.stopPropagation();
        seekVideoAndPlay(Number(marker.getAttribute('data-seek')));
      });
    });
  }

  function seekVideoAndPlay(seconds) {
    const target = Math.max(0, Number(seconds) || 0);
    if (typeof state.seekVideoTo === 'function') {
      state.seekVideoTo(target, { autoPlay: true });
      return;
    }
    const video = document.getElementById('lesson-video');
    if (!video) return;
    video.currentTime = target;
    video.play().catch(() => undefined);
  }

  async function flushVideoProgress(useKeepalive = false) {
    const video = document.getElementById('lesson-video');
    const meta = state.activeLessonMeta;
    if (!video || !meta) return;

    const pos = Math.max(0, getCurrentEffectiveTime(video));
    const dur = getEffectiveDuration(video, getActiveLesson());
    if (Math.abs(pos - state.lastSavedPos) < 0.5 && !useKeepalive) return;

    state.lastSavedAtMs = Date.now();
    state.lastSavedPos = pos;
    if (!useKeepalive) {
      setSyncStatus('saving', 'Salvando...');
    }

    const payload = JSON.stringify({
      lesson_id: meta.id,
      position_seconds: pos,
      duration_seconds: dur,
    });

    try {
      const res = await fetch('/api/progress', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: payload,
        keepalive: useKeepalive,
      });
      if (res.ok && !useKeepalive) {
        const data = await res.json();
        syncLocalCourseSummary(meta.id, data.progress, data.course_summary);
        setSyncStatus('saved', 'Sincronizado');
      } else if (!res.ok && !useKeepalive) {
        setSyncStatus('error', 'Erro ao salvar');
      }
    } catch {
      if (!useKeepalive) {
        setSyncStatus(
          navigator.onLine ? 'error' : 'offline',
          navigator.onLine ? 'Sem conexão' : 'Offline'
        );
      }
    }
  }

  function syncLocalCourseSummary(lessonId, progressRow, courseSummary) {
    if (!state.course) return;
    state.course.completed_lessons = courseSummary.completed_lessons;
    state.course.progress_percent = courseSummary.progress_percent;
    for (const mod of state.course.modules) {
      let modDone = 0;
      for (const l of mod.lessons) {
        if (l.id === lessonId) {
          l.completed = progressRow.completed;
          l.position_seconds = progressRow.position_seconds;
          l.duration_seconds = progressRow.duration_seconds;
        }
        if (l.completed) modDone += 1;
      }
      mod.completed_lessons = modDone;
      mod.progress_percent = mod.lesson_count ? Math.round((modDone * 100) / mod.lesson_count) : 0;
    }

    const headerProg = document.getElementById('header-course-progress');
    if (headerProg) {
      headerProg.querySelector('.mono').textContent = `${courseSummary.progress_percent}%`;
      const fill = headerProg.querySelector('.progress-fill');
      fill.style.width = `${courseSummary.progress_percent}%`;
      fill.classList.toggle('is-done', courseSummary.progress_percent === 100);
    }

    const mobileProg = document.getElementById('mobile-course-progress');
    if (mobileProg) {
      mobileProg.querySelector('.mono').textContent = `${courseSummary.progress_percent}%`;
      const fill = mobileProg.querySelector('.progress-fill');
      fill.style.width = `${courseSummary.progress_percent}%`;
      fill.classList.toggle('is-done', courseSummary.progress_percent === 100);
    }

    const sub = document.getElementById('subbar-completion');
    if (sub) {
      sub.textContent = `${courseSummary.completed_lessons}/${courseSummary.lesson_count} concluídas (${courseSummary.progress_percent}%)`;
    }

    const drawerBadge = document.querySelector('#btn-open-drawer-bar .pill');
    if (drawerBadge) {
      drawerBadge.textContent = `${courseSummary.completed_lessons}/${courseSummary.lesson_count}`;
    }
  }

  async function handleCompleteLesson(goToNext) {
    const lesson = getActiveLesson();
    const video = document.getElementById('lesson-video');
    if (!lesson) return;

    const btnPrimary = document.getElementById('btn-complete-and-next');
    const btnToggle = document.getElementById('btn-toggle-complete');
    if (btnPrimary) btnPrimary.disabled = true;
    if (btnToggle) btnToggle.disabled = true;
    setSyncStatus('saving', 'Salvando...');

    const targetCompleted = goToNext ? true : !lesson.completed;
    try {
      const resp = await api('/progress/complete', {
        method: 'POST',
        body: {
          lesson_id: lesson.id,
          completed: targetCompleted,
          position_seconds: video ? getCurrentEffectiveTime(video) : lesson.position_seconds,
          duration_seconds:
            getEffectiveDuration(video, lesson) || lesson.duration_seconds,
        },
      });

      setSyncStatus('saved', 'Sincronizado');
      syncLocalCourseSummary(lesson.id, resp.progress, resp.course_summary);

      if (goToNext && resp.next_lesson_id) {
        showToast('Aula concluída! Avançando para a próxima.', 'success');
        await switchLesson(resp.next_lesson_id);
        return;
      }

      if (goToNext && !resp.next_lesson_id) {
        showToast('Parabéns! Você concluiu todas as aulas deste curso.', 'success');
      } else {
        showToast(
          targetCompleted ? 'Aula marcada como concluída.' : 'Aula marcada como pendente.',
          'success'
        );
      }

      const metaCard = document.getElementById('lesson-meta-card');
      const updated = getActiveLesson();
      if (metaCard && updated) {
        metaCard.innerHTML = renderLessonMetaInner(updated, getActiveLessonPositionIndex());
        bindLessonMetaButtons();
      }
      updateSyllabusModules(document.getElementById('desktop-syllabus-container'));
      if (state.drawerOpen) {
        updateSyllabusModules(document.getElementById('drawer-root'));
      }
    } catch (err) {
      if (btnPrimary) btnPrimary.disabled = false;
      if (btnToggle) btnToggle.disabled = false;
      showToast(err.message, 'error');
    }
  }

  async function switchLesson(lessonId) {
    if (!state.course || !lessonId) return;
    await flushVideoProgress(false);
    const nextUrl = `/course/${encodeURIComponent(state.course.id)}?lesson=${encodeURIComponent(lessonId)}`;
    window.history.pushState({}, '', nextUrl);
    state.route = parseRoute();
    state.activeLessonId = lessonId;
    const lesson = getActiveLesson();
    state.activeSubtitleIndex = resolveDefaultSubtitleIndex(lesson);
    if (lesson) state.expandedModules.add(lesson.module_id);
    state.editingNoteId = null;
    await loadNotesForActiveLesson();
    renderCourseWorkspace();
  }

  function renderTabPanel() {
    const panel = document.getElementById('tab-panel-content');
    const lesson = getActiveLesson();
    if (!panel || !lesson) return;

    const btnNotes = document.getElementById('tab-btn-notes');
    const btnMats = document.getElementById('tab-btn-materials');
    btnNotes?.classList.toggle('is-active', state.activeTab === 'notes');
    btnNotes?.setAttribute('aria-selected', String(state.activeTab === 'notes'));
    btnMats?.classList.toggle('is-active', state.activeTab === 'materials');
    btnMats?.setAttribute('aria-selected', String(state.activeTab === 'materials'));

    const countBadge = document.getElementById('notes-count-badge');
    if (countBadge) countBadge.textContent = String(state.notes.length);

    if (state.activeTab === 'notes') {
      panel.innerHTML = renderNotesTabMarkup();
      bindNotesEvents();
    } else {
      panel.innerHTML = renderMaterialsTabMarkup(lesson);
      bindMaterialsEvents();
    }
  }

  function renderNotesTabMarkup() {
    const notesListHtml =
      state.notes.length === 0
        ? `
          <div style="padding: 20px; text-align: center; color: var(--on-surface-variant); background: var(--surface-low); border-radius: var(--radius-md); border: var(--hairline-soft);">
            Nenhuma anotação criada nesta aula ainda. Use o campo acima ou pressione <kbd class="mono" style="background:var(--surface-high);padding:2px 6px;border-radius:4px;">N</kbd>.
          </div>
        `
        : state.notes
          .map((note) => {
            if (state.editingNoteId === note.id) {
              return `
                  <article class="note-card is-current" data-note-id="${note.id}">
                    <div class="note-card-head">
                      <div class="note-edit-row">
                        <label for="edit-note-timestamp" style="font-size: 0.76rem; color: var(--on-surface-variant);">Tempo:</label>
                        <input
                          type="text"
                          id="edit-note-timestamp"
                          class="note-ts-input"
                          value="${esc(formatTime(note.timestamp_seconds))}"
                          placeholder="04:18"
                          aria-label="Timestamp da anotação (MM:SS ou segundos)"
                        />
                        <button type="button" class="btn btn-secondary btn-sm" id="btn-edit-capture-time" title="Capturar tempo atual do vídeo">
                          ${icon('clock', 'icon-sm')}
                          <span>Tempo atual</span>
                        </button>
                      </div>
                      <span style="font-size: 0.74rem; color: var(--on-surface-variant);">Editando</span>
                    </div>
                    <textarea class="note-textarea" id="edit-note-textarea" rows="3">${esc(note.content)}</textarea>
                    <div style="display: flex; gap: 8px; justify-content: flex-end; flex-wrap: wrap;">
                      <button type="button" class="btn btn-secondary btn-sm" id="btn-cancel-edit">Cancelar</button>
                      <button type="button" class="btn btn-primary btn-sm" id="btn-save-edit" data-id="${note.id}">Salvar alterações</button>
                    </div>
                  </article>
                `;
            }

            return `
                <article class="note-card" data-note-id="${note.id}" data-note-ts="${note.timestamp_seconds}">
                  <div class="note-card-head">
                    <button type="button" class="timestamp-chip" data-seek-note="${note.timestamp_seconds}" title="Ir para ${formatTime(note.timestamp_seconds)}">
                      ${icon('play', 'icon-sm')}
                      <span>${formatTime(note.timestamp_seconds)}</span>
                    </button>
                    <div style="display: flex; align-items: center; gap: 4px;">
                      <button type="button" class="ctrl-btn" data-edit-note="${note.id}" title="Editar" aria-label="Editar anotação">
                        ${icon('edit', 'icon-sm')}
                      </button>
                      <button type="button" class="ctrl-btn" data-delete-note="${note.id}" title="Excluir" aria-label="Excluir anotação" style="color: var(--error);">
                        ${icon('trash', 'icon-sm')}
                      </button>
                    </div>
                  </div>
                  <div class="note-body">${renderMarkdownSafe(note.content)}</div>
                </article>
              `;
          })
          .join('');

    return `
      <div style="display: flex; flex-direction: column; gap: 14px;">
        <form class="note-composer" id="note-composer-form">
          <div class="note-composer-head">
            <label for="new-note-content" style="font-weight: 500; color: var(--on-surface);">
              Nova anotação sincronizada
            </label>
            <button type="button" class="timestamp-chip" id="btn-capture-time" title="Capturar tempo atual do player">
              ${icon('clock', 'icon-sm')}
              <span id="composer-time-badge">${formatTime(state.noteTimestamp)}</span>
            </button>
          </div>
          <textarea
            id="new-note-content"
            class="note-textarea"
            rows="3"
            placeholder="Escreva observações, comandos ou trechos em Markdown (**negrito**, \`código\`). Atalho: [N]"
          ></textarea>
          <div class="note-composer-foot">
            <span style="font-size: 0.75rem; color: var(--outline);">Suporta Markdown e blocos de código</span>
            <div style="display: flex; gap: 8px; flex-wrap: wrap;">
              ${state.notes.length > 0 ? `
                <button type="button" class="btn btn-secondary btn-sm" id="btn-export-notes">
                  ${icon('download', 'icon-sm')}
                  <span>Exportar .MD</span>
                </button>
              ` : ''}
              <button type="submit" class="btn btn-primary btn-sm" id="btn-submit-note">
                <span>Salvar anotação</span>
              </button>
            </div>
          </div>
        </form>

        <div class="notes-list" id="notes-list">
          ${notesListHtml}
        </div>
      </div>
    `;
  }

  function bindNotesEvents() {
    const textarea = document.getElementById('new-note-content');
    textarea?.addEventListener('focus', () => {
      const video = document.getElementById('lesson-video');
      if (video && textarea.value.trim() === '') {
        state.noteTimestamp = getCurrentEffectiveTime(video);
        const badge = document.getElementById('composer-time-badge');
        if (badge) badge.textContent = formatTime(state.noteTimestamp);
      }
      state.noteTimestampLocked = true;
    });

    document.getElementById('btn-capture-time')?.addEventListener('click', () => {
      const video = document.getElementById('lesson-video');
      state.noteTimestamp = video ? getCurrentEffectiveTime(video) : 0;
      const badge = document.getElementById('composer-time-badge');
      if (badge) badge.textContent = formatTime(state.noteTimestamp);
    });

    document.getElementById('note-composer-form')?.addEventListener('submit', async (e) => {
      e.preventDefault();
      const lesson = getActiveLesson();
      const input = document.getElementById('new-note-content');
      const submitBtn = document.getElementById('btn-submit-note');
      if (!lesson || !input) return;
      const content = input.value.trim();
      if (!content) {
        input.focus();
        return;
      }

      if (submitBtn) {
        submitBtn.disabled = true;
        submitBtn.innerHTML = '<span>Salvando...</span>';
      }
      setSyncStatus('saving', 'Salvando nota...');

      try {
        const created = await api(`/lessons/${encodeURIComponent(lesson.id)}/notes`, {
          method: 'POST',
          body: {
            timestamp_seconds: state.noteTimestamp,
            content,
          },
        });
        state.notes.push(created);
        state.notes.sort((a, b) => a.timestamp_seconds - b.timestamp_seconds || a.id - b.id);
        state.noteTimestampLocked = false;
        lesson.notes_count = state.notes.length;
        setSyncStatus('saved', 'Sincronizado');
        renderTabPanel();
        renderScrubberNoteMarkers();
        updateSyllabusModules(document.getElementById('desktop-syllabus-container'));
        if (state.drawerOpen) updateSyllabusModules(document.getElementById('drawer-root'));
        showToast('Anotação salva.', 'success');
      } catch (err) {
        if (submitBtn) {
          submitBtn.disabled = false;
          submitBtn.innerHTML = '<span>Salvar anotação</span>';
        }
        showToast(err.message, 'error');
      }
    });

    document.getElementById('btn-export-notes')?.addEventListener('click', exportNotesAsMarkdown);

    document.querySelectorAll('[data-seek-note]').forEach((btn) => {
      btn.addEventListener('click', () => {
        seekVideoAndPlay(Number(btn.getAttribute('data-seek-note')));
      });
    });

    document.querySelectorAll('[data-edit-note]').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.editingNoteId = Number(btn.getAttribute('data-edit-note'));
        renderTabPanel();
        document.getElementById('edit-note-textarea')?.focus();
      });
    });

    document.getElementById('btn-edit-capture-time')?.addEventListener('click', () => {
      const video = document.getElementById('lesson-video');
      const tsInput = document.getElementById('edit-note-timestamp');
      if (tsInput) {
        tsInput.value = formatTime(video ? getCurrentEffectiveTime(video) : 0);
      }
    });

    document.getElementById('btn-cancel-edit')?.addEventListener('click', () => {
      state.editingNoteId = null;
      renderTabPanel();
    });

    document.getElementById('btn-save-edit')?.addEventListener('click', async (e) => {
      const saveBtn = e.currentTarget;
      const id = Number(saveBtn.getAttribute('data-id'));
      const editArea = document.getElementById('edit-note-textarea');
      const tsInput = document.getElementById('edit-note-timestamp');
      if (!editArea) return;

      const content = editArea.value.trim();
      if (!content) {
        editArea.focus();
        return;
      }

      const parsedTs = tsInput ? parseTimeInput(tsInput.value) : null;
      if (tsInput && parsedTs === null) {
        showToast('Formato de tempo inválido. Use MM:SS, HH:MM:SS ou segundos.', 'error');
        tsInput.focus();
        return;
      }

      saveBtn.disabled = true;
      saveBtn.textContent = 'Salvando...';
      setSyncStatus('saving', 'Salvando...');

      try {
        const updated = await api(`/notes/${id}`, {
          method: 'PUT',
          body: {
            content,
            ...(parsedTs !== null ? { timestamp_seconds: parsedTs } : {}),
          },
        });
        state.notes = state.notes
          .map((n) => (n.id === id ? updated : n))
          .sort((a, b) => a.timestamp_seconds - b.timestamp_seconds || a.id - b.id);
        state.editingNoteId = null;
        setSyncStatus('saved', 'Sincronizado');
        renderTabPanel();
        renderScrubberNoteMarkers();
        showToast('Anotação atualizada.', 'success');
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Salvar alterações';
        showToast(err.message, 'error');
      }
    });

    document.querySelectorAll('[data-delete-note]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const id = Number(btn.getAttribute('data-delete-note'));
        btn.disabled = true;
        setSyncStatus('saving', 'Removendo...');
        try {
          await api(`/notes/${id}`, { method: 'DELETE' });
          state.notes = state.notes.filter((n) => n.id !== id);
          const lesson = getActiveLesson();
          if (lesson) lesson.notes_count = state.notes.length;
          setSyncStatus('saved', 'Sincronizado');
          renderTabPanel();
          renderScrubberNoteMarkers();
          updateSyllabusModules(document.getElementById('desktop-syllabus-container'));
          if (state.drawerOpen) updateSyllabusModules(document.getElementById('drawer-root'));
          showToast('Anotação removida.', 'success');
        } catch (err) {
          btn.disabled = false;
          showToast(err.message, 'error');
        }
      });
    });
  }

  function highlightCurrentNotes(currentSec) {
    document.querySelectorAll('.note-card[data-note-ts]').forEach((card) => {
      const ts = Number(card.getAttribute('data-note-ts'));
      card.classList.toggle('is-current', Math.abs(currentSec - ts) <= 3.5);
    });
  }

  function exportNotesAsMarkdown() {
    const course = state.course;
    const lesson = getActiveLesson();
    if (!course || !lesson || state.notes.length === 0) return;

    const lines = [
      `# ${course.title}`,
      `## ${lesson.title}`,
      '',
      ...state.notes.map((n) => `### [${formatTime(n.timestamp_seconds)}]\n\n${n.content}\n`),
    ];
    const blob = new Blob([lines.join('\n')], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${lesson.title.replace(/[^a-zA-Z0-9_-]+/g, '_')}_notas.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  }

  function renderMaterialsTabMarkup(lesson) {
    if (lesson.materials.length === 0) {
      return `
        <div style="padding: 20px; text-align: center; color: var(--on-surface-variant); background: var(--surface-low); border-radius: var(--radius-md); border: var(--hairline-soft);">
          Nenhum PDF associado a esta aula ou módulo.
        </div>
      `;
    }

    const scopeLabel = {
      lesson: 'Aula',
      module: 'Módulo',
      course: 'Curso',
    };

    return `
      <div class="materials-list">
        ${lesson.materials
        .map(
          (mat) => `
          <div class="material-item">
            <div class="material-info">
              <div class="material-icon-box">${icon('file')}</div>
              <div style="min-width: 0;">
                <div class="truncate" style="font-weight: 600;">${esc(mat.filename)}</div>
                <div style="display: flex; align-items: center; gap: 8px; font-size: 0.76rem; color: var(--on-surface-variant);">
                  <span class="pill pill-neutral">${scopeLabel[mat.scope] || 'Material'}</span>
                  <span class="mono">${formatBytes(mat.size_bytes)}</span>
                </div>
              </div>
            </div>
            <div style="display: flex; align-items: center; gap: 8px;">
              <button type="button" class="btn btn-secondary btn-sm" data-preview-pdf="${esc(mat.view_url)}" data-pdf-title="${esc(mat.filename)}" data-pdf-download="${esc(mat.download_url)}">
                ${icon('eye', 'icon-sm')}
                <span>Visualizar PDF</span>
              </button>
              <a href="${esc(mat.download_url)}" class="btn btn-primary btn-sm" download="${esc(mat.filename)}" title="Baixar PDF" aria-label="Baixar ${esc(mat.filename)}">
                ${icon('download', 'icon-sm')}
              </a>
            </div>
          </div>
        `
        )
        .join('')}
      </div>
    `;
  }

  function bindMaterialsEvents() {
    document.querySelectorAll('[data-preview-pdf]').forEach((btn) => {
      btn.addEventListener('click', () => {
        openPdfModal(
          btn.getAttribute('data-preview-pdf'),
          btn.getAttribute('data-pdf-title'),
          btn.getAttribute('data-pdf-download')
        );
      });
    });
  }

  function buildSyllabusShellHtml() {
    const course = state.course;
    if (!course) return '';

    return `
      <div class="syllabus-head">
        <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px;">
          <h2 style="margin: 0; font-family: var(--font-display); font-size: 1.05rem;">Ementa do Curso</h2>
          <span class="mono" style="font-size: 0.75rem; color: var(--on-surface-variant);">${course.lesson_count} aulas</span>
        </div>
        <div class="search-box">
          <span class="search-icon">${icon('search', 'icon-sm')}</span>
          <input
            type="search"
            class="search-input syllabus-filter-input"
            style="min-height: 40px; padding-right: 54px; font-size: 0.85rem;"
            value="${esc(state.syllabusSearch)}"
            placeholder="Filtrar aulas e módulos..."
            autocomplete="off"
          />
          <span class="kbd-hint">Ctrl+K</span>
        </div>
      </div>
      <div class="syllabus-modules syllabus-modules-host"></div>
    `;
  }

  function buildSyllabusModulesHtml() {
    const course = state.course;
    if (!course) return '';

    const q = state.syllabusSearch.trim().toLowerCase();
    const modulesHtml = course.modules
      .map((mod) => {
        const filteredLessons = mod.lessons.filter(
          (l) => !q || l.title.toLowerCase().includes(q) || mod.title.toLowerCase().includes(q)
        );
        if (q && filteredLessons.length === 0) return '';

        const isExpanded = q ? true : state.expandedModules.has(mod.id);
        const modDone = mod.lesson_count > 0 && mod.completed_lessons === mod.lesson_count;

        return `
          <div class="module-box">
            <button type="button" class="module-toggle" data-toggle-module="${esc(mod.id)}" aria-expanded="${isExpanded}">
              <div style="display: flex; align-items: center; gap: 10px; min-width: 0;">
                <span class="lesson-status-badge ${modDone ? 'done' : 'pending'}">
                  ${modDone ? icon('check', 'icon-sm') : mod.order + 1}
                </span>
                <div style="min-width: 0;">
                  <div class="truncate" style="font-weight: 600; font-size: 0.9rem; color: ${modDone ? 'var(--secondary)' : 'var(--on-surface)'};">
                    ${esc(mod.title)}
                  </div>
                  <div class="mono" style="font-size: 0.74rem; color: var(--on-surface-variant);">
                    ${mod.completed_lessons}/${mod.lesson_count} aulas • ${mod.progress_percent}%
                  </div>
                </div>
              </div>
              <span style="color: var(--on-surface-variant); display: inline-flex;">
                ${icon(isExpanded ? 'chevronUp' : 'chevronDown', 'icon-sm')}
              </span>
            </button>
            ${isExpanded ? `
              <div class="module-lessons">
                ${filteredLessons
              .map((l) => {
                const active = l.id === state.activeLessonId;
                const badgeClass = active ? 'active' : l.completed ? 'done' : 'pending';
                const badgeInner = active
                  ? icon('play', 'icon-sm')
                  : l.completed
                    ? icon('check', 'icon-sm')
                    : `${l.order + 1}`;
                return `
                      <button type="button" class="lesson-row ${active ? 'is-active' : ''} ${l.completed ? 'is-done' : ''}" data-select-lesson="${esc(l.id)}">
                        <div style="display: flex; align-items: center; gap: 10px; min-width: 0;">
                          <span class="lesson-status-badge ${badgeClass}">${badgeInner}</span>
                          <div style="min-width: 0;">
                            <div class="lesson-row-title truncate" style="font-size: 0.86rem; font-weight: ${active ? '600' : '400'};">
                              ${esc(l.title)}
                            </div>
                            <div class="mono" style="font-size: 0.72rem; color: var(--outline);">
                              ${formatBytes(l.size_bytes)}${l.notes_count > 0 ? ` • ${l.notes_count} nota(s)` : ''}
                            </div>
                          </div>
                        </div>
                        ${active ? '<span class="pill pill-amber">Atual</span>' : ''}
                      </button>
                    `;
              })
              .join('')}
              </div>
            ` : ''}
          </div>
        `;
      })
      .join('');

    return modulesHtml || '<p style="padding: 12px; color: var(--on-surface-variant);">Nenhuma aula encontrada.</p>';
  }

  function updateSyllabusModules(container) {
    if (!container) return;
    const host = container.querySelector('.syllabus-modules-host');
    if (!host) return;
    host.innerHTML = buildSyllabusModulesHtml();
    bindSyllabusListEvents(host);
  }

  function renderSyllabusSidebar() {
    const el = document.getElementById('desktop-syllabus-container');
    if (!el) return;
    el.innerHTML = `<div class="syllabus-card">${buildSyllabusShellHtml()}</div>`;
    bindSyllabusHeadEvents(el);
    updateSyllabusModules(el);
  }

  function renderMobileDrawer() {
    const root = document.getElementById('drawer-root');
    if (!root) return;
    updateBodyScrollLock();
    if (!state.drawerOpen) {
      root.innerHTML = '';
      return;
    }

    root.innerHTML = `
      <div class="drawer-backdrop" id="drawer-backdrop">
        <div class="drawer-sheet" role="dialog" aria-modal="true" aria-label="Ementa do Curso">
          <div class="drawer-top">
            <span style="width: 44px;"></span>
            <div class="drawer-handle" aria-hidden="true"></div>
            <button type="button" class="btn btn-secondary btn-sm" id="btn-close-drawer">
              ${icon('close', 'icon-sm')}
              <span>Fechar</span>
            </button>
          </div>
          ${buildSyllabusShellHtml()}
        </div>
      </div>
    `;

    document.getElementById('btn-close-drawer')?.addEventListener('click', () => {
      state.drawerOpen = false;
      renderMobileDrawer();
    });
    document.getElementById('drawer-backdrop')?.addEventListener('click', (e) => {
      if (e.target.id === 'drawer-backdrop') {
        state.drawerOpen = false;
        renderMobileDrawer();
      }
    });
    bindSyllabusHeadEvents(root);
    updateSyllabusModules(root);
  }

  function bindSyllabusHeadEvents(container) {
    const input = container.querySelector('.syllabus-filter-input');
    input?.addEventListener('input', (e) => {
      state.syllabusSearch = e.target.value;
      document.querySelectorAll('.syllabus-filter-input').forEach((other) => {
        if (other !== e.target) other.value = state.syllabusSearch;
      });
      updateSyllabusModules(document.getElementById('desktop-syllabus-container'));
      if (state.drawerOpen) {
        updateSyllabusModules(document.getElementById('drawer-root'));
      }
    });
  }

  function bindSyllabusListEvents(host) {
    host.querySelectorAll('[data-toggle-module]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const modId = btn.getAttribute('data-toggle-module');
        if (state.expandedModules.has(modId)) {
          state.expandedModules.delete(modId);
        } else {
          state.expandedModules.add(modId);
        }
        updateSyllabusModules(document.getElementById('desktop-syllabus-container'));
        if (state.drawerOpen) {
          updateSyllabusModules(document.getElementById('drawer-root'));
        }
      });
    });

    host.querySelectorAll('[data-select-lesson]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const lessonId = btn.getAttribute('data-select-lesson');
        state.drawerOpen = false;
        renderMobileDrawer();
        if (lessonId && lessonId !== state.activeLessonId) {
          await switchLesson(lessonId);
        }
      });
    });
  }

  function bindCourseStaticEvents() {
    document.getElementById('btn-back-library')?.addEventListener('click', () => navigate('/'));
    document.getElementById('btn-shortcuts')?.addEventListener('click', openShortcutsModal);

    const openDrawer = () => {
      state.drawerOpen = true;
      renderMobileDrawer();
    };
    document.getElementById('btn-open-drawer-top')?.addEventListener('click', openDrawer);
    document.getElementById('btn-open-drawer-bar')?.addEventListener('click', openDrawer);

    document.getElementById('tab-btn-notes')?.addEventListener('click', () => {
      state.activeTab = 'notes';
      renderTabPanel();
    });
    document.getElementById('tab-btn-materials')?.addEventListener('click', () => {
      state.activeTab = 'materials';
      renderTabPanel();
    });

    bindLessonMetaButtons();
  }

  function bindLessonMetaButtons() {
    const lesson = getActiveLesson();
    if (!lesson) return;

    document.getElementById('btn-prev-lesson')?.addEventListener('click', () => {
      if (lesson.prev_lesson_id) switchLesson(lesson.prev_lesson_id);
    });
    document.getElementById('btn-next-lesson')?.addEventListener('click', () => {
      if (lesson.next_lesson_id) switchLesson(lesson.next_lesson_id);
    });
    document.getElementById('btn-autoplay-toggle')?.addEventListener('click', (e) => {
      state.autoplay = !state.autoplay;
      savePref('sabia_autoplay', state.autoplay);
      e.currentTarget.innerHTML = `<span>Autoplay: ${state.autoplay ? 'Ligado' : 'Desligado'}</span>`;
    });
    document.getElementById('btn-toggle-complete')?.addEventListener('click', () => {
      handleCompleteLesson(false);
    });
    document.getElementById('btn-complete-and-next')?.addEventListener('click', () => {
      handleCompleteLesson(true);
    });
  }

  function openPdfModal(viewUrl, title, downloadUrl) {
    const root = document.getElementById('modal-root');
    if (!root) return;
    state.modalOpen = true;
    updateBodyScrollLock();

    root.innerHTML = `
      <div class="modal-backdrop" id="active-modal-backdrop">
        <div class="modal-card" role="dialog" aria-modal="true" aria-label="${esc(title)}">
          <div class="modal-head">
            <strong class="truncate" style="min-width: 0; flex: 1 1 180px;">${esc(title)}</strong>
            <div class="modal-head-actions">
              <a href="${esc(viewUrl)}" target="_blank" rel="noopener" class="btn btn-secondary btn-sm">Abrir em nova aba</a>
              <a href="${esc(downloadUrl)}" class="btn btn-primary btn-sm" download="${esc(title)}">Baixar</a>
              <button type="button" class="btn btn-ghost btn-sm" id="btn-modal-close" aria-label="Fechar visualizador">${icon('close', 'icon-sm')}</button>
            </div>
          </div>
          <div class="modal-body modal-body-pdf">
            <iframe class="pdf-frame" src="${esc(viewUrl)}" title="${esc(title)}"></iframe>
            <p class="pdf-mobile-hint">
              Se o navegador móvel não exibir o PDF embutido, toque em <strong>Abrir em nova aba</strong> ou <strong>Baixar</strong>.
            </p>
          </div>
        </div>
      </div>
    `;
    bindModalClose();
  }

  function openShortcutsModal() {
    const root = document.getElementById('modal-root');
    if (!root) return;
    state.modalOpen = true;
    updateBodyScrollLock();

    const rows = [
      ['Espaço', 'Reproduzir ou pausar vídeo'],
      ['← / →', 'Voltar ou avançar 5 segundos'],
      ['J / L', 'Voltar ou avançar 10 segundos'],
      ['M', 'Silenciar ou reativar áudio'],
      ['F', 'Alternar modo tela cheia'],
      ['N', 'Criar anotação no tempo atual do vídeo'],
      ['Ctrl+K / ⌘K', 'Focar barra de busca'],
      ['Esc', 'Fechar janelas e painéis'],
    ];
    root.innerHTML = `
      <div class="modal-backdrop" id="active-modal-backdrop">
        <div class="modal-card modal-card-sm" role="dialog" aria-modal="true" aria-label="Atalhos de teclado">
          <div class="modal-head">
            <strong>Atalhos de Teclado</strong>
            <button type="button" class="btn btn-ghost btn-sm" id="btn-modal-close" aria-label="Fechar">${icon('close', 'icon-sm')}</button>
          </div>
          <div class="modal-body">
            ${rows
        .map(
          ([k, desc]) => `
              <div style="display: flex; justify-content: space-between; align-items: center; padding: 6px 0; border-bottom: var(--hairline-soft);">
                <span style="color: var(--on-surface-variant);">${desc}</span>
                <kbd class="mono" style="background: var(--surface-high); padding: 3px 8px; border-radius: 5px; font-size: 0.78rem;">${k}</kbd>
              </div>
            `
        )
        .join('')}
          </div>
        </div>
      </div>
    `;
    bindModalClose();
  }

  function bindModalClose() {
    document.getElementById('btn-modal-close')?.addEventListener('click', closeModal);
    document.getElementById('active-modal-backdrop')?.addEventListener('click', (e) => {
      if (e.target.id === 'active-modal-backdrop') closeModal();
    });
  }

  function closeModal() {
    state.modalOpen = false;
    updateBodyScrollLock();
    const root = document.getElementById('modal-root');
    if (root) root.innerHTML = '';
  }

  // Global keyboard shortcuts
  document.addEventListener('keydown', (e) => {
    const key = e.key.toLowerCase();
    if ((e.ctrlKey || e.metaKey) && key === 'k') {
      e.preventDefault();
      const target =
        document.getElementById('library-search-input') ||
        (state.drawerOpen
          ? document.querySelector('#drawer-root .syllabus-filter-input')
          : document.querySelector('#desktop-syllabus-container .syllabus-filter-input'));
      target?.focus();
      return;
    }

    if (e.key === 'Escape') {
      if (state.openPlayerMenu) {
        state.openPlayerMenu = null;
        const host = document.getElementById('player-popover-host');
        if (host) host.innerHTML = '';
      }
      closeModal();
      if (state.drawerOpen) {
        state.drawerOpen = false;
        renderMobileDrawer();
      }
      return;
    }

    const activeTag = document.activeElement?.tagName;
    const isTyping =
      activeTag === 'INPUT' ||
      activeTag === 'TEXTAREA' ||
      activeTag === 'SELECT' ||
      document.activeElement?.isContentEditable;
    if (isTyping || state.route.name !== 'course') return;

    const video = document.getElementById('lesson-video');
    if (!video) return;

    if (e.code === 'Space') {
      e.preventDefault();
      if (video.paused) video.play().catch(() => undefined);
      else video.pause();
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      const target = Math.max(0, getCurrentEffectiveTime(video) - 5);
      if (state.seekVideoTo) state.seekVideoTo(target);
      else video.currentTime = target;
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      const target = getCurrentEffectiveTime(video) + 5;
      if (state.seekVideoTo) state.seekVideoTo(target);
      else video.currentTime = Math.min(video.duration || target, target);
    } else if (key === 'j') {
      e.preventDefault();
      const target = Math.max(0, getCurrentEffectiveTime(video) - 10);
      if (state.seekVideoTo) state.seekVideoTo(target);
      else video.currentTime = target;
    } else if (key === 'l') {
      e.preventDefault();
      const target = getCurrentEffectiveTime(video) + 10;
      if (state.seekVideoTo) state.seekVideoTo(target);
      else video.currentTime = Math.min(video.duration || target, target);
    } else if (key === 'm') {
      e.preventDefault();
      document.getElementById('btn-mute-toggle')?.click();
    } else if (key === 'f') {
      e.preventDefault();
      document.getElementById('btn-fullscreen')?.click();
    } else if (key === 'n') {
      e.preventDefault();
      state.activeTab = 'notes';
      state.noteTimestamp = getCurrentEffectiveTime(video);
      state.noteTimestampLocked = true;
      renderTabPanel();
      document.getElementById('new-note-content')?.focus();
    } else if (e.key === '?') {
      e.preventDefault();
      openShortcutsModal();
    }
  });

  function syncFullscreenButtonUI() {
    const fsBtn = document.getElementById('btn-fullscreen');
    const isFs = Boolean(document.fullscreenElement || document.webkitFullscreenElement);
    if (fsBtn) {
      fsBtn.innerHTML = icon(isFs ? 'exitFullscreen' : 'fullscreen');
      fsBtn.setAttribute('title', isFs ? 'Sair da tela cheia (F)' : 'Tela cheia (F)');
      fsBtn.setAttribute('aria-label', isFs ? 'Sair da tela cheia' : 'Tela cheia');
    }
    if (!isFs) {
      try {
        screen.orientation?.unlock?.();
      } catch {
        // ignore orientation unlock failure
      }
    }
  }

  document.addEventListener('fullscreenchange', syncFullscreenButtonUI);
  document.addEventListener('webkitfullscreenchange', syncFullscreenButtonUI);
  window.addEventListener('resize', updateFilterStripFades);
  window.addEventListener('online', () => {
    setSyncStatus('saved', 'Sincronizado');
    showToast('Conexão restabelecida.', 'success');
  });
  window.addEventListener('offline', () => {
    setSyncStatus('offline', 'Offline');
    showToast('Sem conexão com o servidor. Verifique sua rede ou Tailscale.', 'error');
  });
  window.addEventListener('popstate', handleRouteChange);
  window.addEventListener('pagehide', () => flushVideoProgress(true));
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') flushVideoProgress(true);
  });

  if ('serviceWorker' in navigator) {
    window.addEventListener('load', () => {
      navigator.serviceWorker.register('/sw.js').catch(() => undefined);
    });
  }

  handleRouteChange();
})();
