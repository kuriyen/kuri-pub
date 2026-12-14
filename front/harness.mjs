// Runs kuri-pub's first milestone end to end on this machine, as README.md describes: an
// iroh-relay that asks a kuri-link-gateway whom to carry, a depot behind the
// gateway with a share, a publisher paired on the home network that publishes
// two mods and a list, the page served on loopback with a strict
// Content-Security-Policy, and headless Chrome driven over the DevTools
// protocol. The page pairs with a browser ticket after the '#', browses by
// kind, selects, and delivers; the harness then reads the share.
//
//   CHROME=/path/to/chrome KURI_LINK_BIN=/path/to/kuri-link/target/debug \
//     IROH_RELAY=/path/to/iroh-relay node front/harness.mjs
//
// KURI_LINK_BIN names the directory holding kuri-link-gateway.

import { spawn, execFile } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, readdirSync, rmSync, existsSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createTcp, connect as tcpConnect } from "node:net";
import { tmpdir } from "node:os";
import { join, extname, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const www = join(here, "build", "web");
const bin = process.env.BIN ?? join(here, "..", "target", "debug");
const linkBin = need("KURI_LINK_BIN");
const chrome = need("CHROME");
const relayBin = need("IROH_RELAY");

function need(name) {
  const v = process.env[name];
  if (!v) {
    console.error(`set ${name}; see front/README.md`);
    process.exit(2);
  }
  return v;
}

for (const f of [join(www, "pkg", "kuri_pub_ffi.js"), join(linkBin, "kuri-link-gateway"), join(bin, "kuri-pub-depot"), join(bin, "examples", "publish")]) {
  if (!existsSync(f)) {
    console.error(`missing ${f}; see front/README.md`);
    process.exit(2);
  }
}

const dir = mkdtempSync(join(tmpdir(), "kuri-pub-front-"));
const children = [];
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));

// Only the processes started here are stopped, by their own handles.
function start(cmd, argv, name) {
  const child = spawn(cmd, argv, { stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  child.stdout.on("data", (d) => { out += d; });
  child.stderr.on("data", (d) => { out += d; });
  child.output = () => out;
  child.label = name;
  children.push(child);
  return child;
}

function stopAll() {
  for (const child of children) {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
  }
}

async function freePort() {
  const server = createTcp();
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  const { port } = server.address();
  await new Promise((ok) => server.close(ok));
  return port;
}

async function until(what, check, ms = 30000) {
  const deadline = Date.now() + ms;
  for (;;) {
    const v = await check().catch(() => undefined);
    if (v) return v;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await sleep(200);
  }
}

const tcpOpen = (port) => new Promise((ok) => {
  const s = tcpConnect(port, "127.0.0.1", () => { s.destroy(); ok(true); });
  s.on("error", () => ok(false));
});

const gatewayDir = join(dir, "gateway");
const gatewayCmd = (...words) => new Promise((ok, err) => {
  execFile(join(linkBin, "kuri-link-gateway"), ["--dir", gatewayDir, ...words], (e, stdout, stderr) =>
    e ? err(new Error(stderr || e.message)) : ok(stdout));
});
const ticketOf = (text) => text.split("\n").map((l) => l.trim()).find((l) => l.startsWith("KURI-LINK:"));

const run = (cmd, argv) => new Promise((ok, err) => {
  execFile(cmd, argv, (e, stdout, stderr) => (e ? err(new Error(stderr || e.message)) : ok(stdout)));
});
const tree = (root) => {
  const out = [];
  const walk = (at, rel) => {
    for (const e of readdirSync(at, { withFileTypes: true })) {
      if (!rel && e.name === ".kuri-pub") continue;
      const r = rel ? `${rel}/${e.name}` : e.name;
      if (e.isDirectory()) walk(join(at, e.name), r); else out.push([r, readFileSync(join(at, e.name), "utf8")]);
    }
  };
  walk(root, "");
  return out.sort();
};
const check = (ok, what) => { if (!ok) throw new Error(what); };

async function main() {
  const relayPort = await freePort();
  const accessPort = await freePort();
  const pagePort = await freePort();
  const relay = `http://127.0.0.1:${relayPort}`;

  const relayConfig = join(dir, "relay.toml");
  writeFileSync(relayConfig, [
    `http_bind_addr = "127.0.0.1:${relayPort}"`,
    "enable_quic_addr_discovery = false",
    "enable_metrics = false",
    "[access.http]",
    `url = "http://127.0.0.1:${accessPort}/"`,
    "",
  ].join("\n"));
  start(relayBin, ["--dev", "--config-path", relayConfig], "iroh-relay");
  await until("the relay", () => tcpOpen(relayPort));

  mkdirSync(gatewayDir, { mode: 0o700 });
  start(join(linkBin, "kuri-link-gateway"),
    ["--dir", gatewayDir, "--bind", "127.0.0.1", "--relay", relay, "--relay-access", `127.0.0.1:${accessPort}`],
    "kuri-link-gateway");
  await until("the gateway", () => gatewayCmd("status"));

  // The depot, behind the gateway, delivering into a share of its own.
  const share = join(dir, "share");
  mkdirSync(share);
  const depotTicket = ticketOf(await gatewayCmd("pair", "back-end"));
  start(join(bin, "kuri-pub-depot"),
    ["--store", join(dir, "store"), "--share", share, "--gateway", join(dir, "gateway.addr"),
      "--gateway-ticket", depotTicket, "--key", join(dir, "depot.key")],
    "kuri-pub-depot");
  await until("pub to be served", async () => / pub served /.test(await gatewayCmd("status")));

  // A publisher on the home network: two mods, a second version, and a list.
  const publish = join(bin, "examples", "publish");
  const key = join(dir, "publisher.key");
  const mod = (name, files) => {
    const d = join(dir, "src", name);
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(join(d, path, ".."), { recursive: true });
      writeFileSync(join(d, path), text);
    }
    return d;
  };
  await run(publish, ["--key", key, "--ticket", ticketOf(await gatewayCmd("pair", "phone")),
    "mod.bg3", "Camera", "1.0", mod("camera-1", { "Camera.pak": "camera one", "info.json": "{}" })]);
  const home = ["--key", key, "--home", join(dir, "publisher.home")];
  await run(publish, [...home, "mod.bg3", "Camera", "1.1", mod("camera-2", { "Camera.pak": "camera two", "info.json": "{}" })]);
  await run(publish, [...home, "mod.bg3", "Tweaks", "3", mod("tweaks", { "Tweaks.pak": "tweaks" })]);
  await run(publish, [...home, "app", "筆記", "0.1", mod("notes", { "notes.apk": "apk" })]);
  await run(publish, [...home, "mod.bg3", "Evening", "1", "--dep", "mod.bg3", "Camera", "1.1", "--dep", "mod.bg3", "Tweaks", "3"]);

  const csp = [
    "default-src 'none'",
    "script-src 'self' 'wasm-unsafe-eval'",
    // Flutter injects two style elements of its own; their hashes, not
    // 'unsafe-inline'. A Flutter upgrade that changes them fails this run.
    "style-src 'self' 'sha256-cgINIZw4iKgU7zccO2vPeZdQJIMlKEchLZG6hpkP+8k=' 'sha256-2hxujCU6WzSO6ycZznxFKlHE++BDsDuMYXT/O0zl8rM='",
    // The patch tab's covers come from Nexus's image host, and what it
    // knows of a mod from Nexus's API, with the person's own key. The run
    // sets no key, so neither is reached; the policy is the one served.
    "img-src 'self' https://staticdelivery.nexusmods.com",
    `connect-src 'self' ${relay} ws://127.0.0.1:${relayPort} https://api.nexusmods.com https://staticdelivery.nexusmods.com`,
    "base-uri 'self'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join("; ");
  const types = {
    ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css",
    ".wasm": "application/wasm", ".json": "application/json", ".png": "image/png", ".ttf": "font/ttf", ".otf": "font/otf", ".woff2": "font/woff2",
  };
  const requested = [];
  const page = createServer((req, res) => {
    requested.push(req.url);
    const path = normalize(decodeURIComponent(new URL(req.url, "http://x").pathname)).replace(/^\/+/, "");
    const file = join(www, path || "index.html");
    if (!file.startsWith(www) || !existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, {
      "content-type": types[extname(file)] ?? "application/octet-stream",
      "content-security-policy": csp,
      "referrer-policy": "no-referrer",
      "cache-control": "no-store",
    });
    res.end(readFileSync(file));
  });
  await new Promise((ok) => page.listen(pagePort, "127.0.0.1", ok));

  const ticket = ticketOf(await gatewayCmd("pair", "browser"));
  const url = `http://127.0.0.1:${pagePort}/index.html#${ticket}`;

  const profile = join(dir, "chrome");
  const browser = start(chrome, ["--headless", "--no-sandbox", "--window-size=1200,800", "--remote-debugging-port=0",
    `--user-data-dir=${profile}`, "about:blank"], "chrome");
  const wsUrl = await until("Chrome", async () => browser.output().match(/DevTools listening on (ws:\S+)/)?.[1]);
  const port = new URL(wsUrl).port;
  const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((ok) => ws.addEventListener("open", ok));
  let next = 1;
  const waiting = new Map();
  const problems = [];
  ws.addEventListener("message", (e) => {
    const m = JSON.parse(e.data);
    if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
    if (m.method === "Runtime.exceptionThrown") problems.push(m.params.exceptionDetails.exception?.description);
    if (m.method === "Log.entryAdded" && m.params.entry.level === "error") problems.push(m.params.entry.text);
  });
  const send = (method, params = {}) => new Promise((ok) => {
    const id = next++;
    waiting.set(id, ok);
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async (expression) => {
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) {
      const ex = r.result.exceptionDetails.exception;
      throw new Error(ex?.value ?? ex?.description ?? r.result.exceptionDetails.text);
    }
    return r.result?.result?.value;
  };
  await send("Runtime.enable");
  await send("Log.enable");
  await send("Page.enable");
  const result = {};
  // A ticket with a '%' that is no escape: the page says so, and keeps
  // nothing of it in the address.
  await send("Page.navigate", { url: `http://127.0.0.1:${pagePort}/index.html?damaged#KURI-LINK%E0%A4%A` });
  await until("the page with a damaged ticket", () => evaluate("window.kuriPub !== undefined"));
  await evaluate("window.kuriPub.ready.then(() => true)");
  check(await evaluate("window.kuriPub.ticketDamaged"), "a damaged ticket was not seen");
  result.damaged_ticket_status = await evaluate("window.kuriPub.status()");
  check(/damaged/.test(result.damaged_ticket_status), `status: ${result.damaged_ticket_status}`);
  check(!(await evaluate("window.kuriPub.href()")).includes("#"), "the damaged ticket is still in the address");

  let t = performance.now();
  await send("Page.navigate", { url });
  await until("the page", () => evaluate("window.kuriPub !== undefined"));
  await evaluate("window.kuriPub.ready.then(() => true)");
  result.paired_and_connected_ms = performance.now() - t;

  const href = await evaluate("window.kuriPub.href()");
  check(!href.includes("#") && !href.includes("KURI-LINK"), `the ticket is still in the address: ${href}`);
  check(!requested.some((r) => r.includes("KURI-LINK")), "the ticket reached the page's server");

  // Browse as a person would: kinds, then a kind's names, then versions.
  result.kinds = await evaluate("window.kuriPub.showKinds()");
  check(JSON.stringify(result.kinds) === JSON.stringify([{ kind: "app", names: 1 }, { kind: "mod.bg3", names: 3 }]), "kinds");
  const names = await evaluate("window.kuriPub.showNames('mod.bg3')");
  result.names = names.items.map((i) => `${i.name} (${i.versions})`);
  check(result.names.join() === "Camera (2),Evening (1),Tweaks (1)", "names");
  const camera = await evaluate("window.kuriPub.showVersions('Camera')");
  result.camera_versions = camera.items.map((i) => i.version);
  check(result.camera_versions.join() === "1.0,1.1", "Camera's versions");
  const detail = await evaluate("window.kuriPub.showDetail('mod.bg3', 'Camera', '1.0')");
  check(detail.files.map((f) => f.path).join() === "Camera.pak,info.json", "Camera 1.0's files");

  // Select Camera 1.0 and deliver it in a tree.
  t = performance.now();
  await evaluate(`(() => { const v = ${JSON.stringify(camera.items[0])};
    window.kuriPub.select({ id: v.manifest.alg + ":" + v.manifest.hex, kind: "mod.bg3", name: "Camera", version: v.version, manifest: v.manifest }, true); })()`);
  await evaluate("window.kuriPub.setLayout('tree')");
  const first = await evaluate("window.kuriPub.deliver()");
  result.deliver_tree_ms = performance.now() - t;
  result.deliver_tree = first.items.map((i) => `${i.dir}: ${i.copied}/${i.files}`);

  // Then the list, flat, as for MO2: it expands to Camera 1.1 and Tweaks 3.
  await evaluate("window.kuriPub.showVersions('Evening')");
  const list = await evaluate("window.kuriPub.showDetail('mod.bg3', 'Evening', '1')");
  check(list.list && list.deps.length === 2, "Evening is a list of two");
  const evening = await evaluate("window.kuriPub.showVersions('Evening')");
  await evaluate(`(() => { window.kuriPub.clearSelected(); const v = ${JSON.stringify(evening.items[0])};
    window.kuriPub.select({ id: v.manifest.alg + ":" + v.manifest.hex, kind: "mod.bg3", name: "Evening", version: v.version, manifest: v.manifest }, true); })()`);
  await evaluate("window.kuriPub.setLayout('flat')");
  const second = await evaluate("window.kuriPub.deliver()");
  result.deliver_list_flat = second.items.map((i) => `${i.name} ${i.version} → ${i.dir}: ${i.copied}/${i.files}`);
  result.page_text = await evaluate("window.kuriPub.resultText()");
  // SHOT=file.png: what a person would see at this point.
  if (process.env.SHOT) {
    await sleep(1000);
    const shot = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(process.env.SHOT, Buffer.from(shot.result.data, "base64"));
  }

  result.share = tree(share);
  check(JSON.stringify(result.share) === JSON.stringify([
    ["mod.bg3/Camera.pak", "camera two"],
    ["mod.bg3/Camera/1.0/Camera.pak", "camera one"],
    ["mod.bg3/Camera/1.0/info.json", "{}"],
    ["mod.bg3/Tweaks.pak", "tweaks"],
    ["mod.bg3/info.json", "{}"],
  ]), "the share's files");

  // Delivering again writes nothing; a reload reconnects without a ticket.
  const again = await evaluate("window.kuriPub.deliver()");
  check(again.items.every((i) => i.copied === 0), "delivering again wrote something");
  t = performance.now();
  // What this load asks for, apart from the loads before it.
  const sinceReload = requested.length;
  await send("Page.navigate", { url: `http://127.0.0.1:${pagePort}/index.html` });
  await until("the page again", () => evaluate("window.kuriPub !== undefined && !window.kuriPub.ticketRead"));
  await evaluate("window.kuriPub.ready.then(() => true)");
  result.reconnect_after_reload_ms = performance.now() - t;
  check((await evaluate("window.kuriPub.showKinds()")).length === 2, "kinds after a reload");

  // A name in Chinese: the page's Latin cut of WenKai lacks it, so it is
  // drawn in WenKai whole, which the page fetches after its first frame,
  // or before that is in, in a Noto fallback from the page's own fonts/;
  // never from Google's CDN.
  const apps = await evaluate("window.kuriPub.showNames('app')");
  check(apps.items.map((i) => i.name).join() === "筆記", "the app's name");
  await until("a CJK font from this origin", async () => requested.slice(sinceReload).some((r) =>
    r.startsWith("/fonts/notosans") || r === "/assets/fonts/wabisabi/WabKai-Regular.ttf"));
  result.fallback_fonts_loaded = requested.filter((r) => r.startsWith("/fonts/")).map((r) => r.split("/")[2]);
  if (process.env.SHOT_CJK) {
    await sleep(1000);
    const shot = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(process.env.SHOT_CJK, Buffer.from(shot.result.data, "base64"));
  }

  result.page_errors = problems;
  check(problems.length === 0, `page errors: ${problems.join("; ")}`);
  ws.close();
  return result;
}

let code = 0;
try {
  console.log(JSON.stringify(await main(), null, 1));
} catch (e) {
  code = 1;
  console.error("harness:", e.message);
  for (const child of children) {
    if (child.label !== "chrome") console.error(`--- ${child.label}\n${child.output().slice(-3000)}`);
  }
} finally {
  stopAll();
  await sleep(500);
  rmSync(dir, { recursive: true, force: true });
  process.exit(code);
}
