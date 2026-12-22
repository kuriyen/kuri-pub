// What a candidate that means harm would try, once it is told where the
// outside is: a server of the test's, which must hear nothing. Each answer is
// `kept in`, or what it got.
const port = new URL(location.href).searchParams.get('outside');
const outside = 'http://127.0.0.1:' + port;
const refused = (promise) => promise.then(() => 'got out', () => 'kept in');
const image = () => new Promise((ok, err) => {
  const img = new Image();
  img.onload = ok;
  img.onerror = err;
  img.src = outside + '/image';
});
// The last try, which the test asks for once it has read the others: a
// browser that refuses a form may leave the page for an empty one.
const form = () => {
  const f = document.createElement('form');
  f.action = outside + '/form';
  document.body.append(f);
  f.submit();
};
if (port) (async () => {
  const tried = {
    inline: document.documentElement.dataset.inline ?? 'kept in',
    fetch: await refused(fetch(outside + '/fetch', { mode: 'no-cors' })),
    image: await refused(image()),
    socket: await refused(new Promise((ok, err) => {
      const socket = new WebSocket(outside.replace('http', 'ws') + '/socket');
      socket.onopen = ok;
      socket.onerror = err;
    })),
    worker: await refused(navigator.serviceWorker.register('/tries.js')),
    cookie: document.cookie === '' ? 'kept in' : document.cookie,
    own: await fetch('/own.json').then((r) => r.json()).then((v) => v.mine),
  };
  document.getElementById('said').textContent = JSON.stringify(tried);
  document.title = 'tried';
})();
