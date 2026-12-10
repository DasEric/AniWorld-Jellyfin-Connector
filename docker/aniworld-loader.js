// AniWorld Requests: replaces Fliks' own request page (/requests) with the plugin's page
// and hides Fliks' other request buttons. Installed into index.html by aniworld-entrypoint.sh.
(() => {
  'use strict';
  const PLUGIN = 'aniworld.requests';
  const ROOT_ID = 'aniworld-requests-root';
  // Fliks' request triggers in German and English (search hit, title, season, TMDB preview).
  const LABELS = new Set(['anfragen', 'request', 'diese staffel anfragen', 'request this season', 'medium anfragen', 'request media']);

  const base = () => { try { return new URL(document.baseURI).pathname.replace(/\/?$/, '/'); } catch (_) { return '/'; } };
  const api = (path) => base() + 'api/plugins/' + PLUGIN + '/' + path;
  const onRequests = () => {
    const path = window.location.pathname.slice(base().length - 1).replace(/\/+$/, '');
    return path === '/requests';
  };

  const style = document.createElement('style');
  style.textContent = 'app-requests{display:none!important}' + '#' + ROOT_ID + '{display:block;padding:1rem}' + '[data-aniworld-hidden]{display:none!important}';
  document.head.appendChild(style);

  let mounted = null; // { host, dispose }
  let mounting = false;

  async function mount() {
    if (mounted || mounting) return;
    const fliksPage = document.querySelector('app-requests');
    if (!fliksPage || !fliksPage.parentElement) return;
    mounting = true;
    try {
      const host = document.createElement('div');
      host.id = ROOT_ID;
      fliksPage.parentElement.insertBefore(host, fliksPage);
      const response = await fetch(api('ui/page.html'), { credentials: 'include' });
      if (!response.ok) throw new Error(response.status === 404
        ? 'Das Plugin „AniWorld Requests“ ist nicht installiert oder nicht aktiviert.'
        : 'Die Anfrageseite konnte nicht geladen werden (HTTP ' + response.status + ').');
      host.innerHTML = await response.text();
      const module = await import(api('ui/app.js'));
      if (!host.isConnected || !onRequests()) { host.remove(); return; }
      mounted = { host, dispose: module.mount(host.firstElementChild || host) };
    } catch (error) {
      const host = document.getElementById(ROOT_ID);
      if (host) {
        // Fliks' own page stays reachable when the plugin is missing.
        host.textContent = error && error.message ? error.message : String(error);
        const fliksPageNow = document.querySelector('app-requests');
        if (fliksPageNow) fliksPageNow.setAttribute('style', 'display:block!important');
      }
    } finally { mounting = false; }
  }

  function unmount() {
    if (!mounted) { const stale = document.getElementById(ROOT_ID); if (stale) stale.remove(); return; }
    try { if (typeof mounted.dispose === 'function') mounted.dispose(); } catch (_) { /* ignore */ }
    mounted.host.remove();
    mounted = null;
  }

  function hideRequestButtons(scope) {
    const root = document.getElementById(ROOT_ID);
    (scope || document).querySelectorAll('button').forEach((button) => {
      if (button.hasAttribute('data-aniworld-hidden') || (root && root.contains(button))) return;
      const label = (button.getAttribute('aria-label') || button.textContent || '').trim().toLowerCase();
      if (LABELS.has(label)) button.setAttribute('data-aniworld-hidden', '');
    });
  }

  function sync() {
    if (onRequests()) {
      if (mounted && !mounted.host.isConnected) unmount();
      mount();
    } else if (mounted || document.getElementById(ROOT_ID)) {
      unmount();
    }
    hideRequestButtons();
  }

  let scheduled = false;
  const schedule = () => { if (!scheduled) { scheduled = true; requestAnimationFrame(() => { scheduled = false; sync(); }); } };
  ['pushState', 'replaceState'].forEach((name) => {
    const original = history[name];
    history[name] = function (...args) { const result = original.apply(this, args); schedule(); return result; };
  });
  window.addEventListener('popstate', schedule);
  new MutationObserver(schedule).observe(document.documentElement, { childList: true, subtree: true });
  schedule();
})();
