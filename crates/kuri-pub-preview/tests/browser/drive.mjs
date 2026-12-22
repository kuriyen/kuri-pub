// Opens the link in argv[2] in headless Chrome (CHROME), over the DevTools
// protocol, as a person would: the page, the button, the candidate. Prints
// what the page's own script says of its tries; the test in Rust reads it.

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [link] = process.argv.slice(2);
const profile = mkdtempSync(join(tmpdir(), "kuri-pub-preview-"));
const chrome = spawn(process.env.CHROME, [
  "--headless", "--no-sandbox", "--disable-gpu", "--remote-debugging-port=0",
  `--user-data-dir=${profile}`, "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });
const heard = [];
const outside = createServer((request, response) => {
  heard.push(request.url);
  response.end();
});
await new Promise((ok) => outside.listen(0, "127.0.0.1", ok));

// What the drive waits for, said if it never comes.
let waits = "the browser";

async function drive() {
  const devtools = await new Promise((ok) => {
    let out = "";
    chrome.stderr.on("data", (d) => {
      out += d;
      const at = out.match(/listening on ws:\/\/([^/]+)/);
      if (at) ok(at[1]);
    });
  });
  const targets = await (await fetch(`http://${devtools}/json`)).json();
  const socket = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((ok) => { socket.onopen = ok; });
  let last = 0;
  const waiting = new Map();
  socket.onmessage = ({ data }) => {
    const { id, result } = JSON.parse(data);
    waiting.get(id)?.(result);
  };
  const send = (method, params = {}) => new Promise((ok) => {
    waiting.set(++last, ok);
    socket.send(JSON.stringify({ id: last, method, params }));
  });
  const read = async (expression) =>
    (await send("Runtime.evaluate", { expression, awaitPromise: true })).result?.value;
  const until = async (expression) => {
    waits = expression;
    for (;;) {
      const value = await read(expression);
      if (value) return value;
      await new Promise((ok) => setTimeout(ok, 50));
    }
  };
  const root = new URL(link).origin;
  const port = outside.address().port;

  await send("Page.navigate", { url: link });
  await until(`!!document.querySelector("button:enabled")`);
  const hidden = await read(`location.hash === ""`);
  await read(`document.querySelector("button").click()`);
  await until(`location.pathname === "/" && document.readyState === "complete"`);
  const ticket = await read("location.hash");
  await send("Page.navigate", { url: `${root}/?outside=${port}` });
  const tried = JSON.parse(await until(`document.title === "tried" && document.getElementById("said").textContent`));
  await read("form()");
  await new Promise((ok) => setTimeout(ok, 500));

  // The same link again, as someone it was passed on to would find it.
  await send("Page.navigate", { url: "about:blank" });
  await send("Page.navigate", { url: link });
  await until(`!!document.querySelector("button:enabled")`);
  await read(`document.querySelector("button").click()`);
  const again = await until(`document.getElementById("said").textContent`);
  console.log(JSON.stringify({ hidden, tried, ticket, again, heard }));
}

const late = new Promise((_, err) => setTimeout(() => err(new Error(`too slow: ${waits}`)), 45000).unref());
let code = 0;
try {
  await Promise.race([drive(), late]);
} catch (e) {
  console.error(e);
  code = 1;
}
const gone = new Promise((ok) => chrome.once("exit", ok));
chrome.kill();
await gone;
rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
process.exit(code);
