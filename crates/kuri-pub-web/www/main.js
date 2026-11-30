import init, { newKey, pair, connect } from "./pkg/kuri_pub_web.js";

const $ = (id) => document.getElementById(id);
const status = (text, error = false) => { $("status").textContent = text; $("status").className = error ? "error" : ""; };
const el = (tag, attrs = {}, ...children) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v); else e.setAttribute(k, v);
  }
  e.append(...children);
  return e;
};
const size = (n) => n < 1024 ? `${n} B` : n < 1 << 20 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / (1 << 20)).toFixed(1)} MiB`;

// The ticket comes after the '#': a browser never sends that part to the
// page's server, nor in a Referer. Read it once, then remove it from the
// address bar and the history.
// A ticket cut or mistyped can hold a '%' that is no escape, which
// decodeURIComponent throws on.
let ticket = "", ticketDamaged = false;
try {
  ticket = decodeURIComponent(location.hash.slice(1)).trim();
} catch {
  ticketDamaged = true;
}
if (location.hash) history.replaceState(null, "", location.pathname + location.search);

// What this page keeps between visits: its key and the home's address.
// localStorage is this origin's alone; clearing the site's data means
// pairing again.
const KEY = "kuri-pub.key", HOME = "kuri-pub.home";

const state = { depot: null, kind: null, name: null, selected: new Map() };

async function open() {
  await init();
  let key = localStorage.getItem(KEY), home = localStorage.getItem(HOME);
  if (ticketDamaged) {
    $("pairing").hidden = false;
    status("The ticket after the # is damaged: copy it again, whole", true);
    return null;
  }
  if (ticket) {
    key = key ?? newKey();
    status("Pairing through the home's relay…");
    home = await pair(key, ticket);
    localStorage.setItem(KEY, key);
    localStorage.setItem(HOME, home);
  }
  if (!key || !home) {
    $("pairing").hidden = false;
    status("Not paired");
    return null;
  }
  status("Connecting…");
  state.depot = await connect(key, home);
  status("Connected");
  $("browse").hidden = false;
  $("basket").hidden = false;
  await showKinds();
  return state.depot;
}

async function showKinds() {
  const kinds = JSON.parse(await state.depot.kinds());
  $("kinds").replaceChildren(...kinds.map(({ kind, names }) =>
    el("button", { "data-kind": kind, "aria-pressed": "false", onclick: () => showNames(kind) }, `${kind} `, el("span", { class: "muted" }, names))));
  if (!kinds.length) $("kinds").replaceChildren(el("span", { class: "muted" }, "The depot is empty."));
  return kinds;
}

async function showNames(kind, after = null) {
  state.kind = kind;
  for (const b of $("kinds").children) b.setAttribute?.("aria-pressed", String(b.dataset.kind === kind));
  const page = JSON.parse(await state.depot.list(kind, after));
  if (!after) { $("names").replaceChildren(); $("versions").replaceChildren(); $("detail").replaceChildren(); }
  $("names-title").textContent = kind;
  $("names").append(...page.items.map(({ name, versions, channels }) =>
    el("li", { "data-name": name, onclick: () => showVersions(name) }, name,
      el("span", { class: "muted" }, `${versions} version${versions === 1 ? "" : "s"}`),
      ...Object.entries(channels).map(([c, p]) => el("span", { class: "muted" }, `${c}: ${p.version}`)))));
  const more = $("more-names");
  more.hidden = !page.next;
  more.onclick = () => showNames(kind, page.next);
  return page;
}

async function showVersions(name, after = null) {
  const kind = state.kind;
  state.name = name;
  for (const li of $("names").children) li.setAttribute("aria-current", String(li.dataset.name === name));
  const page = JSON.parse(await state.depot.versions(kind, name, after));
  if (!after) { $("versions").replaceChildren(); $("detail").replaceChildren(); }
  $("versions-title").textContent = name;
  $("versions").append(...page.items.map(({ version, manifest, published }) => {
    const id = `${manifest.alg}:${manifest.hex}`;
    const box = el("input", { type: "checkbox", "aria-label": `Select ${version}` });
    box.checked = state.selected.has(id);
    box.addEventListener("click", (e) => e.stopPropagation());
    box.addEventListener("change", () => select({ id, kind, name, version, manifest }, box.checked));
    return el("li", { "data-version": version, onclick: () => showDetail(kind, name, version) }, box, version,
      el("span", { class: "muted" }, new Date(published).toLocaleString()));
  }));
  const more = $("more-versions");
  more.hidden = !page.next;
  more.onclick = () => showVersions(name, page.next);
  return page;
}

async function showDetail(kind, name, version) {
  for (const li of $("versions").children) li.setAttribute("aria-current", String(li.dataset.version === version));
  const m = JSON.parse(await state.depot.manifest(kind, name, version));
  const rows = m.list
    ? m.deps.map((d) => el("tr", {}, el("td", {}, `${d.kind} ${d.name}`), el("td", {}, d.req)))
    : m.files.map((f) => el("tr", {}, el("td", {}, f.path), el("td", { class: "muted" }, size(f.size))));
  $("detail").replaceChildren(
    el("p", {}, m.list ? `A list of ${m.deps.length}; delivering it delivers each.` : `${m.files.length} file${m.files.length === 1 ? "" : "s"}`),
    el("table", {}, ...rows));
  return m;
}

function select(item, on) {
  if (on) state.selected.set(item.id, item); else state.selected.delete(item.id);
  $("selected").replaceChildren(...[...state.selected.values()].map((i) =>
    el("li", {}, `${i.kind} · ${i.name} · ${i.version}`)));
  $("deliver").disabled = state.selected.size === 0;
}

async function deliver() {
  const digests = [...state.selected.values()].map((i) => i.manifest);
  $("deliver").disabled = true;
  $("result").className = "";
  $("result").textContent = "Delivering…";
  try {
    const reply = JSON.parse(await state.depot.deliver(JSON.stringify(digests), $("layout").value));
    $("result").textContent = reply.items.map((i) =>
      `${i.kind} ${i.name} ${i.version} → ${i.dir}: ${i.copied} of ${i.files} files written (${size(i.bytes)})`).join("\n");
    return reply;
  } catch (e) {
    $("result").className = "error";
    $("result").textContent = e.message;
    throw e;
  } finally {
    $("deliver").disabled = state.selected.size === 0;
  }
}
$("deliver").onclick = () => deliver().catch(() => {});

const ready = open().catch((e) => { status(e.message, true); throw e; });

// For tests driving the page: the same steps a person takes.
window.kuriPub = { ready, ticketRead: ticket !== "", ticketDamaged, href: () => location.href, state, showKinds, showNames, showVersions, showDetail, select, deliver };
