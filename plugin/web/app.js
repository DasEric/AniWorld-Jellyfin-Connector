// AniWorld Requests for Fliks: the request page that replaces Fliks' own /requests view.
// Loaded by aniworld-loader.js as an ES module; `mount(host)` renders into the host element.

const PLUGIN = 'aniworld.requests';

function basePath() {
  try { return new URL(document.baseURI).pathname.replace(/\/?$/, '/'); } catch (_) { return '/'; }
}
const API = basePath() + 'api/plugins/' + PLUGIN + '/';
const FLIKS = basePath() + 'api/';

class HttpError extends Error {
  constructor(message, status) { super(message); this.status = status; }
}

// A 401 means Fliks' access cookie expired while only this page was used. Fliks renews it
// itself on its next start, so the page reloads once instead of handling Fliks' tokens.
function sessionExpired() {
  const key = 'aniworld-requests-reloaded';
  const last = Number(sessionStorage.getItem(key)) || 0;
  if (Date.now() - last > 60000) { sessionStorage.setItem(key, String(Date.now())); window.location.reload(); }
}

async function readError(response) {
  try {
    const payload = await response.clone().json();
    if (payload && typeof payload.error === 'string' && payload.error.trim()) return payload.error;
    if (payload && typeof payload.message === 'string' && payload.message.trim()) return payload.message;
  } catch (_) { /* not JSON */ }
  if (response.status === 403) return 'Dafür fehlt dir die Berechtigung.';
  if (response.status === 404) return 'Das AniWorld-Plugin ist in Fliks nicht installiert oder nicht aktiviert.';
  return response.statusText || 'Anfrage fehlgeschlagen.';
}

async function request(base, path, options) {
  const opts = options || {};
  let url = base + path;
  if (opts.query) url += '?' + new URLSearchParams(opts.query).toString();
  const init = { method: opts.method || 'GET', credentials: 'include', headers: { Accept: 'application/json' } };
  if (opts.body !== undefined) { init.headers['Content-Type'] = 'application/json'; init.body = JSON.stringify(opts.body); }
  const response = await fetch(url, init);
  if (response.status === 401) { sessionExpired(); throw new HttpError('Deine Fliks-Sitzung ist abgelaufen. Die Seite wird neu geladen…', 401); }
  if (opts.raw) { if (!response.ok) throw new HttpError(await readError(response), response.status); return response; }
  const text = await response.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch (_) { data = null; }
  if (!response.ok) {
    const message = data && typeof data.error === 'string' && data.error.trim() ? data.error : await readError(new Response(text, { status: response.status, statusText: response.statusText }));
    const error = new HttpError(message, response.status); error.data = data; throw error;
  }
  return data;
}
const call = (path, options) => request(API, path, options);
const fliks = (path, options) => request(FLIKS, path, options);

// ---- Library check: what Fliks already holds of a title, per audio language ----------
function libraryTitle(value) {
  return String(value || '').replace(/\(\s*\d{4}\s*\)/g, ' ').normalize('NFKD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
}
function trackLanguages(list) { return (Array.isArray(list) ? list : []).map((entry) => entry && entry.language).filter((value) => typeof value === 'string' && value); }
function tracksOf(file) {
  const info = file && file.streamInfo || {};
  return [trackLanguages(info.audio), trackLanguages(info.subtitles), trackLanguages(info.video)];
}
function yearOf(item) {
  const match = String(item && (item.year || item.release_year) || '').match(/^(\d{4})/);
  return match ? Number(match[1]) : null;
}
// Same rules as before: exact title (or original/alternative title), a conflicting year
// excludes, a known year prefers exact matches, and several undated titles stay ambiguous.
function pickMatch(candidates, year) {
  const usable = candidates.filter((media) => !(year && media.year && media.year !== year));
  if (year) { const exact = usable.filter((media) => media.year === year); if (exact.length) return exact.length === 1 ? exact[0] : null; }
  return usable.length === 1 ? usable[0] : null;
}
async function findInLibrary(title, kinds) {
  const wanted = libraryTitle(title);
  if (!wanted) return [];
  const term = String(title).replace(/\(\s*\d{4}\s*\)/g, ' ').trim().slice(0, 120);
  const page = await fliks('media', { query: { q: term, type: kinds.join(','), limit: '50' } });
  const list = page && Array.isArray(page.data) ? page.data : [];
  return list.filter((media) => [media.title, media.originalTitle].concat(media.alternativeTitles || []).some((name) => libraryTitle(name) === wanted));
}
async function librarySnapshot(item, kinds) {
  const snapshot = { movie: null, episodes: [] };
  try {
    const title = item.title || item.name || '';
    const candidates = await findInLibrary(title, kinds);
    const year = yearOf(item);
    for (const kind of kinds) {
      const match = pickMatch(candidates.filter((media) => media.type === kind), year);
      if (!match) continue;
      const detail = await fliks('media/' + encodeURIComponent(match.id));
      const files = Array.isArray(detail.files) ? detail.files : [];
      if (kind === 'movie') { snapshot.movie = files.map(tracksOf); continue; }
      const episodes = new Map();
      (detail.seasons || []).forEach((season) => (season.episodes || []).forEach((episode) => {
        episodes.set(episode.id, [season.seasonNumber, episode.episodeNumber, episode.endEpisodeNumber || episode.episodeNumber]);
      }));
      files.forEach((file) => {
        const numbers = episodes.get(file.episodeId);
        if (numbers && numbers.every((value) => Number.isInteger(value))) snapshot.episodes.push(numbers.concat(tracksOf(file)));
      });
    }
  } catch (_) { /* the library check is advisory: on failure nothing counts as present */ }
  return snapshot;
}

export function mount(view) {
  const q = (name) => view.querySelector('[data-mf="' + name + '"]');
  const state = { status: {}, sources: [], detail: null, source: '', tab: 'search', deletionJobs: new Set(), username: '' };
  let mineTimer = null;
  let mineLoading = false;
  let mineRendered = false;
  let mineVisible = true;
  let visibilityListenerAttached = false;
  let disposed = false;
  let searchGeneration = 0;
  let detailGeneration = 0;
  let discoverGeneration = 0;
  const live = () => !disposed && view.isConnected;
  const categoryLabel = (category) => ({ movie: 'Film', series: 'Serie / Anime' })[category] || category;
  function availableSources() {
    const category = (state.status.categories || []).find((item) => item.id === q('category').value);
    const types = category ? category.media_types || [] : [];
    return state.sources.filter((item) => (item.media_types || []).some((kind) => types.includes(kind)));
  }

  let toastTimer = null;
  function notice(message, error) {
    q('notice').innerHTML = '';
    if (!message) return;
    if (!error) return toast(message);
    const box = document.createElement('div'); box.className = 'mf-notice mf-error'; box.textContent = message; q('notice').appendChild(box);
  }
  function toast(message) {
    const host = q('toast');
    if (!host) return;
    if (toastTimer) clearTimeout(toastTimer);
    host.textContent = message; host.classList.add('show');
    toastTimer = setTimeout(() => { toastTimer = null; host.classList.remove('show'); }, 5000);
  }
  function emptyLine(host, message) {
    host.replaceChildren();
    const box = document.createElement('div'); box.className = 'mf-emptyline'; box.textContent = message; host.appendChild(box);
  }
  function dialogNotice(message, error) {
    const host = q('dialog-notice'); host.innerHTML = '';
    if (!message) return;
    const box = document.createElement('div'); box.className = 'mf-notice' + (error ? ' mf-error' : ''); box.textContent = message; host.appendChild(box);
    if (typeof box.scrollIntoView === 'function') box.scrollIntoView({ block: 'nearest' });
  }
  function switchTab(name) {
    state.tab = name;
    if (name !== 'mine') stopMinePolling();
    view.querySelectorAll('.mf-tab').forEach((b) => b.classList.toggle('active', b.dataset.tab === name));
    view.querySelectorAll('.mf-panel').forEach((p) => p.classList.toggle('active', p.dataset.panel === name));
    if (name === 'mine') loadMine({ initial: !mineRendered });
    if (name === 'admin') loadAdmin();
    if (name === 'media') loadMedia();
  }
  function loadMedia() {
    if (!live()) return;
    if (!q('downloads').children.length) q('downloads').innerHTML = '<div class="mf-empty">Laden…</div>';
    loadDownloads(false);
  }
  view.querySelectorAll('.mf-tab').forEach((b) => b.addEventListener('click', () => switchTab(b.dataset.tab)));

  // Maintenance must be impossible to overlook; the server enforces it as well.
  function maintenanceMessage() { return state.status.maintenanceMessage || 'Anfragen sind derzeit deaktiviert.'; }
  function guardRequestButton() {
    if (!state.status.maintenance) return;
    q('request').disabled = true; q('request').textContent = 'Anfragen deaktiviert';
  }
  function applyMaintenance() {
    const on = Boolean(state.status.maintenance);
    q('maintenance').hidden = !on; q('maintenance-text').textContent = on ? maintenanceMessage() : '';
    q('dialog-maintenance').hidden = !on; q('dialog-maintenance-text').textContent = on ? maintenanceMessage() : '';
    if (on) guardRequestButton();
    else if (q('request').textContent === 'Anfragen deaktiviert') q('request').textContent = 'Anfragen';
    view.querySelectorAll('[data-mf-handover]').forEach((button) => { button.disabled = on; button.title = on ? 'Im Wartungsmodus deaktiviert' : ''; });
  }
  async function refreshStatus() {
    try {
      const status = await call('status');
      if (!live()) return;
      state.status = Object.assign({}, state.status, status); applyMaintenance();
    } catch (_) { /* the last known state stays visible */ }
  }
  async function boot() {
    try {
      fliks('auth/me').then((me) => { state.username = me && me.username || ''; }).catch(() => {});
      state.status = await call('status');
      if (!live()) return;
      q('mode').textContent = state.status.mode === 'automatic' ? 'Direkter Download' : 'Freigabe durch Admin';
      if (!state.status.configured) notice('Das Plugin ist noch nicht mit dem H0melab Downloader verbunden. Ein Admin muss Adresse und API-Key in den Plugin-Einstellungen eintragen.', true);
      applyMaintenance();
      const data = await call('sources');
      if (!live()) return;
      state.sources = Array.isArray(data.sources) ? data.sources : [];
      (state.status.categories || []).forEach((item) => {
        const option = document.createElement('option'); option.value = item.id; option.textContent = item.label; q('category').appendChild(option);
      });
      await Promise.all([loadDiscover(), detectAdmin()]);
    } catch (error) { if (live()) { notice(error.message, true); q('discover').replaceChildren(); } }
  }
  async function loadDiscover() {
    if (!live()) return;
    const host = q('discover');
    const generation = ++discoverGeneration;
    const category = q('category').value;
    const sources = availableSources();
    host.replaceChildren();
    if (!sources.length) { host.innerHTML = '<div class="mf-empty">Keine freigegebene Quelle für diese Kategorie verfügbar.</div>'; return; }
    const rows = new Map();
    sources.forEach((item) => {
      const section = document.createElement('section'); section.className = 'mf-discoverrow';
      const heading = document.createElement('h3'); heading.className = 'mf-discoverhead'; heading.textContent = item.label;
      const grid = document.createElement('div'); grid.className = 'mf-discovergrid'; grid.textContent = 'Laden…';
      section.append(heading, grid); host.appendChild(section); rows.set(item.id, { section, grid });
    });
    let nextSource = 0;
    const maximum = Math.max(1, Math.min(4, Number(state.status.maxSearchSources) || 4));
    await Promise.all(Array.from({ length: Math.min(maximum, sources.length) }, async () => {
      while (nextSource < sources.length && !disposed && generation === discoverGeneration) {
        const item = sources[nextSource++];
        let definition;
        try {
          const data = await call('discover', { query: { mediaType: category, source: item.id } });
          definition = (data.sections || []).find((section) => section.source === item.id) || { items: [], error: 'Die Quelle hat keine gültige Empfehlungsantwort geliefert.' };
        } catch (error) { definition = { items: [], error: error.message }; }
        if (disposed || generation !== discoverGeneration || !view.isConnected) return;
        const row = rows.get(item.id); row.grid.replaceChildren();
        (definition.items || []).forEach((entry) => row.grid.appendChild(createMediaCard(entry, item.id, item.label)));
        if (definition.error) { const error = document.createElement('div'); error.className = 'mf-notice mf-error'; error.textContent = definition.error; row.section.appendChild(error); }
        if (!row.grid.children.length && !definition.error) row.section.remove();
      }
    }));
    if (!disposed && generation === discoverGeneration && view.isConnected && !host.children.length)
      host.innerHTML = '<div class="mf-empty">Zurzeit sind keine Empfehlungen verfügbar.</div>';
  }
  async function detectAdmin() {
    if (!live()) return;
    try {
      const items = await call('admin/requests');
      if (!live()) return;
      view.querySelector('[data-tab="admin"]').hidden = false;
      renderRequests(q('admin'), items, true);
    } catch (_) { /* normal users receive 403 */ }
  }

  function syncSearchMode() {
    const searching = q('query').value.trim().length > 0;
    q('discover').hidden = searching;
    q('results').hidden = !searching;
    if (!searching) q('results').innerHTML = '';
  }
  function resetSearch() { searchGeneration++; closeDetail(); q('results').replaceChildren(); q('query').value = ''; syncSearchMode(); notice(''); loadDiscover(); }
  q('category').addEventListener('change', resetSearch);
  q('query').addEventListener('input', () => { searchGeneration++; closeDetail(); q('results').innerHTML = ''; syncSearchMode(); });
  q('search-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    const generation = ++searchGeneration;
    const keyword = q('query').value.trim();
    const category = q('category').value;
    const maximum = Math.max(1, Math.min(32, Number(state.status.maxSearchSources) || 8));
    const sources = availableSources();
    syncSearchMode(); notice('');
    const host = q('results'); host.innerHTML = '';
    const pending = document.createElement('div'); pending.className = 'mf-empty'; pending.textContent = 'Weitere Quellen werden durchsucht…'; host.appendChild(pending);
    if (!sources.length) { pending.remove(); notice('Keine freigegebene Quelle verfügbar.', true); return; }
    let resultCount = 0; let errorCount = 0;
    let nextSource = 0;
    await Promise.all(Array.from({ length: Math.min(maximum, sources.length) }, async () => {
      while (nextSource < sources.length && generation === searchGeneration && !disposed) {
        const item = sources[nextSource++];
        let groups;
        try {
          const data = await call('search', { query: { query: keyword, source: item.id, mediaType: category } });
          if (!Array.isArray(data.groups) || !data.groups.length) throw new Error('Die Quelle hat keine gültige Suchantwort geliefert.');
          groups = data.groups;
        } catch (error) {
          groups = [{ source: item.id, label: item.label, error: error.message }];
        }
        if (disposed || generation !== searchGeneration || !view.isConnected) return;
        const rendered = await appendResults(host, groups, pending, generation);
        resultCount += rendered.count; errorCount += rendered.errors;
      }
    }));
    if (disposed || generation !== searchGeneration || !view.isConnected) return;
    pending.remove();
    if (!resultCount && !errorCount) host.innerHTML = '<div class="mf-empty">Keine Treffer gefunden.</div>';
  });

  async function appendResults(host, groups, before, generation) {
    let count = 0; let errors = 0;
    const rank = rankFor(generation);
    for (const group of groups) {
      const results = group.data && Array.isArray(group.data.results) ? group.data.results : [];
      if (!rank.strong && results.some((item) => relevanceOf(item) !== null && relevanceOf(item) >= STRONG_MATCH)) {
        rank.strong = true;
        rank.filler.forEach((card) => card.remove());
        rank.weak = rank.weak.filter((card) => !rank.filler.includes(card)); rank.filler = [];
      }
      for (const item of results) {
        if (disposed || generation !== searchGeneration || !view.isConnected) return { count, errors };
        const relevance = relevanceOf(item);
        if (rank.strong && relevance !== null && relevance < KEEP_MATCH) continue;
        const card = createMediaCard(item, group.source, group.label);
        sharePosters(rank, card, item, group.source);
        if (relevance !== null && relevance >= STRONG_MATCH) host.insertBefore(card, rank.weak[0] || before);
        else {
          host.insertBefore(card, before); rank.weak.push(card);
          if (relevance !== null && relevance < KEEP_MATCH) rank.filler.push(card);
        }
        count++;
        if (count % 24 === 0) await new Promise((resolve) => setTimeout(resolve, 0));
      }
      if (disposed || generation !== searchGeneration || !view.isConnected) return { count, errors };
      if (group.error) {
        errors++;
        const box = document.createElement('div'); box.className = 'mf-notice mf-error mf-sourceerror';
        box.textContent = group.label + ' konnte nicht durchsucht werden, die übrigen Quellen werden angezeigt. (' + group.error + ')';
        host.insertBefore(box, host.firstChild);
      }
    }
    return { count, errors };
  }

  // As soon as any source has a real title match, filler from every source is dropped.
  const STRONG_MATCH = 0.75; const KEEP_MATCH = 0.7;
  const searchRank = { generation: -1, strong: false, filler: [], weak: [], posters: new Map(), waiting: new Map() };
  function rankFor(generation) {
    if (searchRank.generation !== generation) Object.assign(searchRank, { generation, strong: false, filler: [], weak: [], posters: new Map(), waiting: new Map() });
    return searchRank;
  }
  function titleKey(item) { return String((item && (item.title || item.name)) || '').toLowerCase().replace(/<[^>]*>/g, '').replace(/[^\p{L}\p{N}]+/gu, ''); }
  function addCover(card, poster) {
    if (typeof card.insertBefore !== 'function' || (card.querySelector && card.querySelector('.mf-cover'))) return;
    const cover = document.createElement('img'); cover.className = 'mf-cover'; cover.loading = 'lazy'; cover.alt = '';
    card.insertBefore(cover, card.firstChild); loadCover(cover, poster);
  }
  function sharePosters(rank, card, item) {
    const key = titleKey(item); if (!key) return;
    const poster = item.poster_url || item.cover_url;
    if (poster) {
      if (!rank.posters.has(key)) rank.posters.set(key, poster);
      (rank.waiting.get(key) || []).forEach((waiting) => addCover(waiting, poster)); rank.waiting.delete(key);
    } else if (rank.posters.has(key)) {
      addCover(card, rank.posters.get(key));
    } else {
      rank.waiting.set(key, (rank.waiting.get(key) || []).concat([card]));
    }
  }
  function relevanceOf(item) { return item && typeof item.relevance === 'number' ? item.relevance : null; }
  function createMediaCard(item, sourceId, sourceLabel) {
    const card = document.createElement('article'); card.className = 'mf-card'; card.tabIndex = 0;
    const poster = item.poster_url || item.cover_url;
    if (poster) {
      const cover = document.createElement('img'); cover.className = 'mf-cover'; cover.loading = 'lazy'; cover.alt = '';
      card.appendChild(cover); loadCover(cover, poster);
    }
    const body = document.createElement('div'); body.className = 'mf-cardbody';
    const title = document.createElement('div'); title.className = 'mf-cardtitle'; title.textContent = item.title || item.name || 'Unbekannter Titel';
    const source = document.createElement('div'); source.className = 'mf-source';
    source.textContent = [sourceLabel || sourceId, item.grouped_series ? 'Serie · Staffeln/Folgen im Detail' : '', item.year].filter(Boolean).join(' · ');
    body.append(title, source); card.appendChild(body);
    const open = () => openDetail(item, sourceId);
    card.addEventListener('click', open);
    card.addEventListener('keydown', (event) => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); open(); } });
    return card;
  }
  // Posters come through the plugin (Fliks only loads images from its own address).
  async function loadCover(image, posterUrl) {
    let objectUrl = '';
    try {
      const response = await call('image', { query: { url: posterUrl }, raw: true });
      const blob = await response.blob();
      if (!blob.type.startsWith('image/')) throw new Error('Ungültiger Bildtyp');
      if (disposed || !image.isConnected) return;
      objectUrl = URL.createObjectURL(blob); image.src = objectUrl;
      image.addEventListener('load', () => URL.revokeObjectURL(objectUrl), { once: true });
      image.addEventListener('error', () => { URL.revokeObjectURL(objectUrl); image.remove(); }, { once: true });
    } catch (_) {
      if (objectUrl) URL.revokeObjectURL(objectUrl);
      image.remove();
    }
  }

  async function openDetail(item, source, subtitleLanguage = 'none', preferredLanguage = state.status.defaultLanguage) {
    const rawUrl = item.url || item.link || item.series_url;
    if (!rawUrl) return notice('Der Treffer enthält keine Quell-URL.', true);
    const generation = ++detailGeneration;
    // Soft subtitles exist where the downloader offers them: SerienStream and ZDF.
    const subtitles = source === 'sto' || source === 'zdf';
    q('subtitle-field').hidden = !subtitles;
    q('subtitle').value = subtitles ? subtitleLanguage : 'none';
    q('subtitle').onchange = () => openDetail(item, source, q('subtitle').value, q('language').value || preferredLanguage);
    state.source = source; state.detail = null; q('overlay').style.display = 'flex'; focusDialog('close'); refreshStatus();
    q('detail-title').textContent = item.title || item.name || 'Laden…'; q('description').textContent = 'Vorhandene Staffeln und Episoden werden geprüft…';
    q('plan').innerHTML = '<div class="mf-empty">Bestand in Fliks wird geprüft…</div>'; dialogNotice(''); q('request').textContent = 'Anfragen'; q('request').disabled = true;
    setOptions(q('language'), [], ''); setOptions(q('provider'), [], '');
    try {
      const sourceObj = state.sources.find((s) => s.id === source);
      const knownTypes = sourceObj && sourceObj.media_types || [];
      const type = ['movie', 'series'].includes(item.media_type) ? item.media_type : knownTypes.length === 1 ? knownTypes[0] : 'series';
      const kinds = ['movie', 'series'].includes(item.media_type) ? [item.media_type] : ['movie', 'series'];
      const library = await librarySnapshot(item, kinds);
      if (disposed || generation !== detailGeneration || !view.isConnected) return;
      const payload = { title: item.title || item.name || 'Unbekannter Titel', seriesUrl: rawUrl, source, mediaType: type, subtitleLanguage: q('subtitle').value, library };
      const plan = await call('requests/plan', { method: 'POST', body: payload });
      if (disposed || generation !== detailGeneration || !view.isConnected) return;
      state.detail = Object.assign(payload, { mediaType: plan.is_movie ? 'movie' : 'series', title: plan.title || payload.title, plan });
      q('detail-title').textContent = state.detail.title;
      q('description').textContent = plan.description || 'Keine Beschreibung verfügbar.';
      const advertised = plan.providers && typeof plan.providers === 'object'
        ? Object.keys(plan.providers).filter((language) => Array.isArray(plan.providers[language]) && plan.providers[language].length) : [];
      const providerLanguages = Object.keys(plan.coverage || {}).length ? Object.keys(plan.coverage) : advertised;
      const languages = providerLanguages.slice();
      // Never silently preselect another audio language when the configured one is unavailable.
      if (preferredLanguage && !languages.includes(preferredLanguage)) languages.unshift(preferredLanguage);
      setOptions(q('language'), languages, preferredLanguage);
      const syncProviders = () => {
        const available = plan.providers && Array.isArray(plan.providers[q('language').value]) ? plan.providers[q('language').value] : [];
        setOptions(q('provider'), available, state.status.defaultProvider);
        const coverage = plan.coverage && plan.coverage[q('language').value];
        const missing = coverage ? coverage.missing_count : plan.missing_count;
        const unavailable = coverage ? coverage.unavailable_count : 0;
        q('request').disabled = !missing || available.length === 0; guardRequestButton();
        q('plan').replaceChildren();
        const summary = document.createElement('div'); summary.className = 'mf-plan';
        const headline = document.createElement('div');
        headline.textContent = coverage ? q('language').value + ': Bestand in dieser Sprache'
          : (plan.missing_count ? plan.missing_count + ' fehlende Inhalte.' : 'Bereits vorhanden.');
        summary.appendChild(headline);
        if (!providerLanguages.length) headline.textContent = 'Keine Sprache mit verfügbaren Providern bestätigt. Bitte später erneut prüfen.';
        else if (!coverage && !available.length) headline.textContent = 'Die gewählte Sprache ist derzeit nicht bestätigt. Bitte später erneut prüfen oder ausdrücklich eine andere Sprache auswählen.';
        else if (coverage) {
          const stats = document.createElement('div'); stats.className = 'mf-stats';
          [[coverage.available_count + '/' + plan.total_count, 'an der Quelle bestätigt', ''],
            [coverage.existing_count, 'bereits vorhanden', coverage.existing_count ? 'good' : ''],
            [missing, 'werden angefragt', missing ? 'good' : ''],
            [unavailable, 'nicht bestätigt', unavailable ? 'warn' : '']].forEach(([value, label, tone]) => {
            const stat = document.createElement('div'); stat.className = 'mf-stat' + (tone ? ' ' + tone : '');
            const number = document.createElement('span'); number.className = 'mf-statvalue'; number.textContent = String(value);
            const caption = document.createElement('span'); caption.className = 'mf-statlabel'; caption.textContent = label;
            stat.append(number, caption); stats.appendChild(stat);
          });
          summary.appendChild(stats);
          if (unavailable && missing) {
            const note = document.createElement('div'); note.className = 'mf-plannote';
            note.textContent = 'Nicht bestätigte Inhalte bleiben offen; die übrigen werden in dieser Sprache geladen.';
            summary.appendChild(note);
          }
        }
        if (missing > 500) {
          const note = document.createElement('div'); note.className = 'mf-plannote';
          note.textContent = 'Ein Serienauftrag mit ' + Math.ceil(missing / 500) + ' fortsetzbaren Arbeitsabschnitten.';
          summary.appendChild(note);
        }
        q('plan').appendChild(summary);
      };
      q('language').onchange = syncProviders; syncProviders();
    } catch (error) { if (!disposed && generation === detailGeneration && view.isConnected) { q('description').textContent = ''; q('plan').innerHTML = ''; dialogNotice(error.message, true); } }
  }
  function setOptions(select, values, preferred) {
    const clean = Array.from(new Set(values.filter(Boolean))); select.innerHTML = '';
    clean.forEach((value) => { const option = document.createElement('option'); option.value = value; option.textContent = value; select.appendChild(option); });
    if (clean.includes(preferred)) select.value = preferred;
  }
  q('request').addEventListener('click', async () => {
    if (!state.detail || !state.detail.plan || !q('language').value || !q('provider').value) {
      dialogNotice('Die Anfrage ist noch nicht vollständig vorbereitet. Bitte den Titel schließen und erneut öffnen.', true);
      return;
    }
    const detail = state.detail;
    const generation = detailGeneration;
    dialogNotice('Anfrage wird übermittelt…');
    q('request').textContent = 'Wird übermittelt…';
    q('request').disabled = true;
    try {
      const payload = { planToken: detail.plan.plan_token || '', title: detail.title, seriesUrl: detail.seriesUrl, source: detail.source, mediaType: detail.mediaType, language: q('language').value, provider: q('provider').value, subtitleLanguage: detail.subtitleLanguage || 'none', library: detail.library, username: state.username };
      const result = await call('requests/automatic', { method: 'POST', body: payload });
      if (disposed || generation !== detailGeneration || !view.isConnected) return;
      const message = detail.title + ' wurde erfolgreich angefragt.' + (result.status === 'pending' ? ' Die Anfrage wartet auf Freigabe.' : ' Die Verarbeitung läuft im Hintergrund.');
      closeDetail(); notice(message);
    } catch (error) {
      if (!disposed && generation === detailGeneration && view.isConnected) { dialogNotice(error.message, true); refreshStatus(); }
    } finally {
      if (!disposed && generation === detailGeneration && view.isConnected) { q('request').textContent = 'Anfragen'; q('request').disabled = !q('language').value || !q('provider').value; guardRequestButton(); }
    }
  });
  function closeDetail() {
    detailGeneration++;
    state.detail = null;
    q('overlay').style.display = 'none';
    if (detailOpener && typeof detailOpener.focus === 'function' && detailOpener.isConnected) detailOpener.focus({ preventScroll: true });
    detailOpener = null;
  }
  let detailOpener = null;
  function focusDialog(name) {
    if (toastTimer) { clearTimeout(toastTimer); toastTimer = null; }
    if (q('toast')) q('toast').classList.remove('show');
    if (name === 'close' && !detailOpener && view.contains(document.activeElement)) detailOpener = document.activeElement;
    const target = q(name); if (target && typeof target.focus === 'function') target.focus({ preventScroll: true });
  }
  q('close').addEventListener('click', closeDetail); q('cancel').addEventListener('click', closeDetail); q('overlay').addEventListener('click', (e) => { if (e.target === q('overlay')) closeDetail(); });
  q('delete-overlay').addEventListener('click', (e) => { if (e.target === q('delete-overlay')) closeDeletePreview(); });
  view.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    if (q('delete-overlay').style.display === 'flex') { event.preventDefault(); closeDeletePreview(); }
    else if (q('overlay').style.display === 'flex') { event.preventDefault(); closeDetail(); }
  });

  function stopMinePolling() { if (mineTimer) clearTimeout(mineTimer); mineTimer = null; }
  function scheduleMineRefresh(hasActiveDownload) {
    stopMinePolling();
    if (!hasActiveDownload || !live() || !mineVisible || state.tab !== 'mine' || document.visibilityState === 'hidden') return;
    mineTimer = setTimeout(() => loadMine({ initial: false }), 5000);
  }
  function onVisibilityChange() {
    if (disposed) return;
    if (document.visibilityState === 'hidden') stopMinePolling();
    else if (state.tab === 'mine' && mineVisible) loadMine({ initial: !mineRendered });
  }
  function setVisibilityListener(enabled) {
    if (disposed) enabled = false;
    if (enabled && !visibilityListenerAttached) { document.addEventListener('visibilitychange', onVisibilityChange); visibilityListenerAttached = true; }
    else if (!enabled && visibilityListenerAttached) { document.removeEventListener('visibilitychange', onVisibilityChange); visibilityListenerAttached = false; }
  }
  async function loadMine(options) {
    if (!live() || mineLoading || !mineVisible) return;
    mineLoading = true;
    const initial = Boolean(options && options.initial) || !mineRendered;
    if (initial) q('mine').innerHTML = '<div class="mf-empty">Laden…</div>';
    try {
      const items = await call('requests/mine');
      let progress = [];
      if (items.some((item) => item.status === 'queued' && item.aniWorldQueueId)) {
        try { progress = (await call('requests/progress')).items || []; } catch (_) { /* request list remains available */ }
      }
      if (!live() || !mineVisible) return;
      const byQueue = new Map(progress.map((item) => [item.queue_id, item]));
      renderRequests(q('mine'), items, false, byQueue);
      mineRendered = true;
      const hasActiveDownload = items.some((item) => ['ready', 'processing', 'queued'].includes(item.status))
        || progress.some((item) => item.status === 'queued' || item.status === 'running');
      scheduleMineRefresh(hasActiveDownload);
    } catch (error) {
      if (!live()) return;
      if (!mineRendered) emptyLine(q('mine'), error.message);
      else notice('Meine Anfragen konnten nicht aktualisiert werden: ' + error.message, true);
      scheduleMineRefresh(true);
    } finally { mineLoading = false; }
  }
  async function loadAdmin() {
    if (!live()) return;
    q('admin').innerHTML = '<div class="mf-empty">Laden…</div>';
    try {
      const items = await call('admin/requests');
      if (live()) renderRequests(q('admin'), items, true);
      await loadDownloads(true);
    } catch (error) { if (live()) emptyLine(q('admin'), error.message); }
  }
  q('test-connection').addEventListener('click', async () => {
    try {
      const result = await call('admin/test', { method: 'POST' });
      if (result.ok) notice('Verbindung zum H0melab Downloader steht' + (result.version ? ' (Version ' + result.version + ')' : '') + (result.scope ? ', API-Key-Recht: ' + result.scope : '') + '.');
      else notice('Keine Verbindung zum H0melab Downloader: ' + (result.error || 'unbekannter Fehler'), true);
    } catch (error) { notice(error.message, true); }
  });
  async function loadDownloads(admin) {
    const host = q(admin ? 'admin-downloads' : 'downloads');
    try {
      const groups = await call(admin ? 'admin/downloads' : 'downloads/mine');
      if (!live()) return;
      host.replaceChildren();
      if (groups.some((group) => group.deleting) && !state.deletionJobs.size) pollDeletions();
      if (!admin) { renderMedia(host, groups); return; }
      if (!groups.length) emptyLine(host, 'Noch keine nachweislich zugeordneten Downloads vorhanden.');
      groups.forEach((group) => {
        const card = document.createElement('article'); card.className = 'mf-request'; card.dataset.downloadId = group.id;
        const title = document.createElement('div'); title.className = 'mf-requesttitle'; title.textContent = group.title; card.appendChild(title);
        const meta = document.createElement('div'); meta.className = 'mf-meta';
        meta.textContent = group.files.length + ' Dateien · Angefragt: ' + Array.from(new Set(group.files.map((file) => file.language))).join(', ');
        card.appendChild(meta);
        const files = document.createElement('div'); files.className = 'mf-filelist';
        group.files.forEach((file) => {
          const row = document.createElement('div'); row.className = 'mf-file';
          const name = document.createElement('div'); name.className = 'mf-filename'; name.textContent = file.name;
          const audio = (file.streams || []).filter((stream) => stream.codec_type === 'audio').map((stream) => stream.tags && stream.tags.language).filter(Boolean);
          const details = document.createElement('div');
          details.textContent = file.state + ' · Tonspuren: ' + (audio.join(', ') || 'unbekannt')
            + ' · ' + ({ verified: 'Sprache bestätigt', mismatch: 'Tonspur weicht von der Anfrage ab', unknown: 'Sprachprüfung unbestätigt' }[file.verification] || 'Sprachprüfung unbestätigt');
          if (file.verification === 'mismatch') row.classList.add('mf-error');
          if (file.subtitleLanguage === 'deu') {
            details.textContent += ' · Untertitel Deutsch: ' + ({ verified: 'bestätigt', missing: 'fehlen', unknown: 'Prüfung offen' }[file.subtitleVerification] || 'Prüfung offen');
            if (file.subtitleVerification === 'missing') row.classList.add('mf-error');
          }
          row.append(name, details); files.appendChild(row);
        });
        if (files.children.length) card.appendChild(files);
        const actions = document.createElement('div'); actions.className = 'mf-actions';
        const button = document.createElement('button'); button.type = 'button'; button.className = 'mf-btn danger';
        if (group.canDelete && group.deleting) { card.classList.add('deleting'); button.disabled = true; button.textContent = 'Wird gelöscht…'; actions.appendChild(button); card.appendChild(actions); }
        else if (group.canDelete) { button.textContent = 'Zugeordnete Downloads löschen'; button.onclick = () => deleteDownload('admin/downloads', group.id, true); actions.appendChild(button); card.appendChild(actions); }
        host.appendChild(card);
      });
    } catch (error) { if (live()) emptyLine(host, error.message); }
  }
  function formatSize(bytes) {
    const value = Number(bytes) || 0;
    if (value <= 0) return '';
    const units = ['B', 'KB', 'MB', 'GB', 'TB']; let size = value; let unit = 0;
    while (size >= 1024 && unit < units.length - 1) { size /= 1024; unit++; }
    return size.toLocaleString('de-DE', { maximumFractionDigits: unit >= 3 ? 1 : 0 }) + ' ' + units[unit];
  }
  // The Fliks poster of an own download: the single library title with the same name.
  async function libraryPoster(image, title, mediaType) {
    try {
      const matches = (await findInLibrary(title, [mediaType === 'series' ? 'series' : 'movie'])).filter((media) => media.posterUrl);
      if (matches.length !== 1 || !image.isConnected) { image.remove(); return; }
      image.onerror = () => image.remove(); image.src = matches[0].posterUrl;
    } catch (_) { image.remove(); }
  }
  function lockReason(files) {
    const states = new Set(files.map((file) => file.state));
    if (states.has('existing') && !states.has('changed')) return 'Nicht löschbar: Die Dateien lagen schon vor deiner Anfrage auf dem Server.';
    if (states.has('changed') && !states.has('existing')) return 'Nicht löschbar: Die Dateien wurden seit dem Download verändert oder verschoben.';
    if (states.has('existing') && states.has('changed')) return 'Nicht löschbar: Dateien waren schon vorhanden oder wurden seit dem Download verändert.';
    return 'Nicht löschbar: Der Downloader kann diese Dateien gerade nicht als deine nachweisen.';
  }
  function renderMedia(host, groups) {
    if (!groups.length) { emptyLine(host, 'Du hast noch keine eigenen Filme oder Serien heruntergeladen.'); return; }
    groups.forEach((group) => {
      const card = document.createElement('article'); card.className = 'mf-card mf-mediacard'; card.dataset.downloadId = group.id;
      const total = group.files.reduce((sum, file) => sum + (Number(file.size) || 0), 0);
      const cover = document.createElement('img'); cover.className = 'mf-cover'; cover.loading = 'lazy'; cover.alt = '';
      card.appendChild(cover); libraryPoster(cover, group.title, group.mediaType);
      const body = document.createElement('div'); body.className = 'mf-cardbody';
      const title = document.createElement('div'); title.className = 'mf-cardtitle'; title.textContent = group.title;
      const meta = document.createElement('div'); meta.className = 'mf-source';
      meta.textContent = [group.mediaType === 'series' ? 'Serie' : 'Film', group.files.length === 1 ? '1 Datei' : group.files.length + ' Dateien', formatSize(total)].filter(Boolean).join(' · ');
      body.append(title, meta); card.appendChild(body);
      if (group.deleting) {
        card.classList.add('deleting'); card.setAttribute('aria-disabled', 'true');
        const badge = document.createElement('span'); badge.className = 'mf-mediadelete'; badge.textContent = 'Wird gelöscht…'; card.appendChild(badge);
      } else if (group.canDelete) {
        const badge = document.createElement('span'); badge.className = 'mf-mediadelete'; badge.textContent = 'Löschen'; card.appendChild(badge);
        card.tabIndex = 0; card.setAttribute('role', 'button'); card.setAttribute('aria-label', group.title + ' löschen');
        const open = () => deleteDownload('downloads', group.id, false);
        card.addEventListener('click', open);
        card.addEventListener('keydown', (event) => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); open(); } });
      } else {
        card.classList.add('locked');
        const reason = document.createElement('div'); reason.className = 'mf-source mf-lockreason';
        reason.textContent = lockReason(group.files); body.appendChild(reason); card.title = reason.textContent;
      }
      host.appendChild(card);
    });
  }
  async function deleteDownload(base, id, admin) {
    try {
      const preview = await call(base + '/' + encodeURIComponent(id) + '/preview', { method: 'POST' });
      if (!live()) return;
      state.deletion = { base, admin, id, title: preview.title, token: preview.token, running: false };
      const total = formatSize((preview.files || []).reduce((sum, file) => sum + (Number(file.size) || 0), 0));
      q('delete-title').textContent = admin ? preview.title : '„' + preview.title + '“ wirklich löschen?';
      q('delete-message').textContent = preview.message;
      q('delete-count').textContent = (preview.count === 1 ? '1 Datei' : preview.count + ' Dateien') + (total ? ' (' + total + ')' : '') + ' werden endgültig vom Server gelöscht:';
      q('delete-files').replaceChildren();
      preview.files.forEach((file) => { const row = document.createElement('li'); row.textContent = file.name; q('delete-files').appendChild(row); });
      q('delete-progress').textContent = '';
      q('delete-confirm').disabled = false;
      q('delete-overlay').style.display = 'flex'; q('delete-cancel').focus();
    } catch (error) { if (live()) notice(error.message, true); }
  }
  function closeDeletePreview() {
    if (state.deletion && state.deletion.running) return;
    state.deletion = null; q('delete-overlay').style.display = 'none';
  }
  q('delete-cancel').addEventListener('click', closeDeletePreview); q('delete-close').addEventListener('click', closeDeletePreview);
  q('delete-confirm').addEventListener('click', async () => {
    const selection = state.deletion;
    if (!selection || selection.running) return;
    selection.running = true; q('delete-confirm').disabled = true;
    q('delete-progress').textContent = 'Löschauftrag wird übergeben…';
    try {
      const result = await call(selection.base + '/delete', { method: 'POST', body: { token: selection.token } });
      if (!live()) return;
      state.deletionJobs.add(result.jobId);
      markDeleting(selection.id);
      notice('„' + (result.title || selection.title || 'Titel') + '“ wird im Hintergrund gelöscht. Du kannst währenddessen weitermachen.');
      pollDeletions();
    } catch (error) { if (live()) notice(error.message, true); }
    finally { selection.running = false; if (live()) closeDeletePreview(); }
  });
  function markDeleting(id) {
    view.querySelectorAll('[data-download-id]').forEach((card) => {
      if (card.dataset.downloadId !== id) return;
      card.classList.add('deleting'); card.setAttribute('aria-disabled', 'true');
      const badge = card.querySelector('.mf-mediadelete'); if (badge) badge.textContent = 'Wird gelöscht…';
      card.querySelectorAll('button.danger').forEach((button) => { button.disabled = true; button.textContent = 'Wird gelöscht…'; });
    });
  }
  let deletionTimer = 0;
  async function pollDeletions() {
    clearTimeout(deletionTimer);
    if (!live()) return;
    let jobs = [];
    try { jobs = await call('downloads/deletions'); } catch (_) { /* retried below */ }
    if (!live()) return;
    let finished = false;
    (Array.isArray(jobs) ? jobs : []).forEach((job) => {
      if (job.state === 'running') { state.deletionJobs.add(job.id); return; }
      if (!state.deletionJobs.delete(job.id)) return;
      finished = true;
      if (job.state === 'failed') notice('„' + job.title + '“ konnte nicht gelöscht werden: ' + (job.message || 'unbekannter Fehler'), true);
      else if (job.conflicts) notice('„' + job.title + '“: ' + job.deleted + ' gelöscht, ' + job.conflicts + ' Dateien wegen Änderungen oder Dateifehlern übersprungen.', true);
      else notice('„' + job.title + '“ wurde gelöscht. Der Speicher ist wieder frei.');
    });
    if (finished) { loadDownloads(false); if (state.tab === 'admin') loadDownloads(true); }
    if (state.deletionJobs.size) deletionTimer = setTimeout(pollDeletions, 3000);
  }
  function renderRequests(host, items, admin, progressByQueue) {
    const values = Array.isArray(items) ? items : [];
    if (!values.length) {
      if (host.children.length !== 1 || !host.firstElementChild.classList.contains('mf-empty')) host.innerHTML = '<div class="mf-empty">Keine Anfragen vorhanden.</div>';
      return;
    }
    const firstVisible = Array.from(host.querySelectorAll('.mf-request')).find((card) => card.getBoundingClientRect().bottom >= 0);
    const anchorId = firstVisible && firstVisible.dataset.requestId;
    const anchorTop = firstVisible ? firstVisible.getBoundingClientRect().top : null;
    const existing = new Map(Array.from(host.querySelectorAll('.mf-request')).map((card) => [card.dataset.requestId, card]));
    host.querySelectorAll('.mf-empty').forEach((node) => node.remove());
    values.forEach((item, index) => {
      const key = String(item.id);
      const card = existing.get(key) || createRequestCard(key);
      existing.delete(key);
      updateRequestCard(card, item, admin, progressByQueue && progressByQueue.get(item.aniWorldQueueId));
      const atIndex = host.children[index];
      if (atIndex !== card) host.insertBefore(card, atIndex || null);
    });
    existing.forEach((card) => card.remove());
    if (anchorId && anchorTop !== null) {
      const anchor = Array.from(host.querySelectorAll('.mf-request')).find((card) => card.dataset.requestId === anchorId);
      if (anchor) { const delta = anchor.getBoundingClientRect().top - anchorTop; if (Math.abs(delta) > 0.5) window.scrollBy(0, delta); }
    }
  }
  function createRequestCard(key) {
    const card = document.createElement('article'); card.className = 'mf-request'; card.dataset.requestId = key;
    const top = document.createElement('div'); top.className = 'mf-requesttop';
    const left = document.createElement('div');
    const title = document.createElement('div'); title.className = 'mf-requesttitle'; title.dataset.role = 'title';
    const meta = document.createElement('div'); meta.className = 'mf-meta'; meta.dataset.role = 'meta';
    const pill = document.createElement('span'); pill.dataset.role = 'pill';
    left.append(title, meta); top.append(left, pill);
    const progressBox = document.createElement('div'); progressBox.className = 'mf-requestprogress'; progressBox.dataset.role = 'progress';
    const track = document.createElement('div'); track.className = 'mf-requestprogresstrack';
    const fill = document.createElement('div'); fill.className = 'mf-requestprogressfill'; fill.dataset.role = 'progress-fill'; track.appendChild(fill);
    const detail = document.createElement('div'); detail.className = 'mf-meta'; detail.dataset.role = 'progress-detail'; progressBox.append(track, detail);
    const error = document.createElement('div'); error.className = 'mf-notice mf-error'; error.dataset.role = 'error';
    const actions = document.createElement('div'); actions.className = 'mf-actions'; actions.dataset.role = 'actions';
    card.append(top, progressBox, error, actions);
    return card;
  }
  function updateRequestCard(card, item, admin, progress) {
    card.querySelector('[data-role="title"]').textContent = item.title;
    card.querySelector('[data-role="meta"]').textContent = [admin ? item.username : '', categoryLabel(item.mediaType), item.selectionLabel || ((item.episodes || []).length + ' Episoden'), item.language, item.subtitleLanguage === 'deu' ? 'Untertitel: Deutsch' : '', new Date(item.createdUtc).toLocaleString()].filter(Boolean).join(' · ');
    const pill = card.querySelector('[data-role="pill"]'); pill.className = 'mf-pill ' + item.status; pill.textContent = progressLabel(progress) || statusLabel(item.status);
    const progressBox = card.querySelector('[data-role="progress"]'); progressBox.hidden = !progress;
    if (progress) {
      card.querySelector('[data-role="progress-fill"]').style.width = Math.max(0, Math.min(100, Number(progress.percent) || 0)) + '%';
      card.querySelector('[data-role="progress-detail"]').textContent = progressDetail(progress);
    }
    const error = card.querySelector('[data-role="error"]'); error.hidden = !item.error; error.textContent = item.error || '';
    const actions = card.querySelector('[data-role="actions"]'); actions.innerHTML = '';
    if (admin && (item.status === 'pending' || item.status === 'failed')) {
      const approve = document.createElement('button'); approve.type = 'button'; approve.className = 'mf-btn'; approve.textContent = item.status === 'failed' ? 'Erneut versuchen' : 'Freigeben'; approve.dataset.mfHandover = '1'; approve.disabled = Boolean(state.status.maintenance); if (approve.disabled) approve.title = 'Im Wartungsmodus deaktiviert'; approve.onclick = () => decide(item.id, 'approve');
      const reject = document.createElement('button'); reject.type = 'button'; reject.className = 'mf-btn danger'; reject.textContent = 'Ablehnen'; reject.onclick = () => decide(item.id, 'reject'); actions.append(approve, reject);
    } else if (!admin && item.status === 'pending') {
      const withdraw = document.createElement('button'); withdraw.type = 'button'; withdraw.className = 'mf-btn danger'; withdraw.textContent = 'Anfrage zurückziehen'; withdraw.onclick = () => withdrawRequest(item.id); actions.appendChild(withdraw);
    }
    actions.hidden = !actions.children.length;
  }
  async function decide(id, action) { try { await call('admin/requests/' + id + '/' + action, { method: 'POST', body: action === 'reject' ? { reason: 'Vom Administrator abgelehnt.' } : {} }); await loadAdmin(); } catch (error) { if (live()) notice(error.message, true); } }
  async function withdrawRequest(id) { if (!window.confirm('Diese noch nicht freigegebene Anfrage zurückziehen?')) return; try { await call('requests/' + id, { method: 'DELETE' }); await loadMine(); } catch (error) { if (live()) notice(error.message, true); } }
  function progressLabel(progress) {
    if (!progress) return '';
    if (progress.status === 'running') return progress.total_episodes > 1 ? progress.current_episode + ' von ' + progress.total_episodes + ' gedownloaded' : 'Wird gedownloaded';
    return ({ queued: 'Wartet auf Download', completed: 'Fertig', partial: 'Teilweise fertig', failed: 'Fehlgeschlagen', cancelled: 'Abgebrochen', paused: 'Pausiert' })[progress.status] || '';
  }
  function progressDetail(progress) { const phase = ({ download: 'Download', ffmpeg: 'Verarbeitung' })[progress.phase] || 'Download'; const episodes = progress.total_episodes > 1 ? ' · ' + progress.current_episode + '/' + progress.total_episodes + ' Episoden' : ''; return phase + ': ' + Math.round(Number(progress.percent) || 0) + '%' + episodes; }
  function statusLabel(status) { return ({ pending: 'Wartet auf Freigabe', ready: 'Wartet auf Vorbereitung', processing: 'Wird vorbereitet', queued: 'Wartet auf Download', completed: 'Fertig', available: 'Bereits in Fliks vorhanden', partial: 'Teilweise fertig', cancelled: 'Abgebrochen', rejected: 'Abgelehnt', withdrawn: 'Zurückgezogen', failed: 'Fehlgeschlagen' })[status] || status; }
  q('refresh-mine').addEventListener('click', () => { loadMine({ initial: !mineRendered }); });
  q('refresh-media').addEventListener('click', loadMedia); q('refresh-admin').addEventListener('click', loadAdmin);
  setVisibilityListener(true);
  view.addEventListener('viewshow', () => { if (disposed) return; mineVisible = true; setVisibilityListener(true); if (state.tab === 'mine') loadMine({ initial: !mineRendered }); });
  view.addEventListener('viewhide', () => { mineVisible = false; stopMinePolling(); setVisibilityListener(false); closeDetail(); });
  boot();
  return function dispose() {
    if (disposed) return;
    disposed = true;
    clearTimeout(deletionTimer);
    mineVisible = false;
    stopMinePolling();
    setVisibilityListener(false);
    if (toastTimer) clearTimeout(toastTimer);
    searchGeneration++;
    detailGeneration++;
    discoverGeneration++;
  };
}

export const version = '3.0.0';
