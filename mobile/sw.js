// Only public, unparameterized shell files. No API requests or credentials.
const CACHE = 'chime-shell-1';
const SHELL = ['/', '/style.css', '/app.js', '/manifest.webmanifest',
  '/icon.svg', '/icon-192.png', '/icon-512.png'];

self.addEventListener('install', event => {
  event.waitUntil(caches.open(CACHE).then(cache => cache.addAll(SHELL.map(url =>
    new Request(url, { cache: 'reload', credentials: 'omit', redirect: 'error' })))));
});
self.addEventListener('activate', event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(keys
    .filter(key => key.startsWith('chime-shell-') && key !== CACHE)
    .map(key => caches.delete(key)))));
});
self.addEventListener('fetch', event => {
  const request = event.request;
  const url = new URL(request.url);
  const path = url.pathname === '/index.html' ? '/' : url.pathname;
  if (request.method !== 'GET' || url.origin !== self.location.origin || url.search ||
      request.headers.has('Authorization') || !SHELL.includes(path)) return;
  event.respondWith(fetch(request).catch(() =>
    caches.open(CACHE).then(cache => cache.match(path))));
});
