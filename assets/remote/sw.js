// Pilox Remote's service worker. Chrome runs it only on a secure origin (HTTPS, or the
// phone's "insecure origins treated as secure" flag set to this PC's address); on plain HTTP
// the page never registers it. It keeps the app shell so the home-screen app opens and
// says "PC unreachable" when the PC is away. Network first: a new Pilox build is picked up
// at once. Only the shell's own files are cached; live data never is.
const CACHE = "pilox-remote-3";
const SHELL = ["./", "pair", "seal.js", "manifest.webmanifest", "icon-192.png", "icon-512.png"];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((names) => Promise.all(names.filter((n) => n !== CACHE).map((n) => caches.delete(n))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (e) => {
  const req = e.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  const scope = new URL(self.registration.scope);
  const rel = url.pathname.startsWith(scope.pathname) ? url.pathname.slice(scope.pathname.length) : null;
  if (url.origin !== scope.origin || rel === null || url.search) return;
  // Only the shell's files: every live route goes to the network.
  const key = rel === "" ? "./" : rel;
  if (!SHELL.includes(key)) return;
  e.respondWith(
    fetch(req)
      .then((res) => {
        if (res.ok) {
          const copy = res.clone();
          caches.open(CACHE).then((c) => c.put(key, copy));
        }
        return res;
      })
      .catch(() => caches.open(CACHE).then((c) => c.match(key)).then((r) => r || Response.error()))
  );
});
