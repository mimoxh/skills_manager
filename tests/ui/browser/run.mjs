#!/usr/bin/env node
/**
 * 用无头 Edge 或 Chrome 打开构建产物，注入合成后端，走一遍关键流程并截图。
 *
 *   npm run build
 *   npm install --prefix .temp/verify --no-audit playwright-core@1.65.2   # 只装一次，不进依赖
 *   npm run test:ui:browser [截图目录]
 *
 * 不启动桌面程序，不读写任何本机数据，也不允许页面向外发请求。
 */
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import { flows } from "./flows.mjs";

const root = resolve(import.meta.dirname, "../../..");
const dist = join(root, "dist");
assert(existsSync(join(dist, "index.html")), "先运行 npm run build");
const { chromium } = createRequire(join(root, ".temp/verify/package.json"))("playwright-core");
const out = process.argv[2] ? resolve(process.argv[2]) : join(root, ".temp/proof/ui");
mkdirSync(out, { recursive: true });

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
const server = createServer((request, response) => {
  const path = join(dist, decodeURIComponent(new URL(request.url, "http://x").pathname));
  const file = path.startsWith(dist) && existsSync(path) && statSync(path).isFile() ? path : join(dist, "index.html");
  response.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream" });
  response.end(readFileSync(file));
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = `http://127.0.0.1:${server.address().port}`;
const backend = readFileSync(join(import.meta.dirname, "backend.js"), "utf8");
const browser = await chromium.launch({ channel: process.env.UI_BROWSER ?? (process.platform === "win32" ? "msedge" : "chrome") });
// 合成后端是 Windows 机器；在 Mac 上跑时把 UA 的平台部分换成 Windows，About 卡才显示同一变体。
const probe = await browser.newPage();
const userAgent = (await probe.evaluate(() => navigator.userAgent)).replace(/\(Macintosh[^)]*\)|\(X11[^)]*\)|\(Linux[^)]*\)/, "(Windows NT 10.0; Win64; x64)");
await probe.close();

/** 打开一个全新的页面；控制台报错、页面异常和对外请求都算失败。 */
async function open({ mac = false, desktop = true, width = 1280, height = 820, storage = {}, synthetic = {}, scheme = "light", reducedMotion = "reduce" } = {}) {
  const context = await browser.newContext({
    viewport: { width, height }, colorScheme: scheme, reducedMotion,
    userAgent: mac ? userAgent.replace(/\(Windows[^)]*\)/, "(Macintosh; Intel Mac OS X 10_15_7)") : userAgent,
  });
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin });
  const page = await context.newPage();
  const problems = [];
  page.setDefaultTimeout(6000);
  page.on("console", (message) => message.type() === "error" && problems.push(`console.error：${message.text()}`));
  page.on("pageerror", (error) => problems.push(`页面异常：${error.message}`));
  await page.route("**/*", (route) => {
    if (new URL(route.request().url()).origin === origin) return route.continue();
    problems.push(`对外请求：${route.request().url()}`);
    return route.abort();
  });
  await page.addInitScript(({ storage, synthetic }) => {
    if (!sessionStorage.getItem("ready")) {
      sessionStorage.setItem("ready", "1");
      for (const [key, value] of Object.entries(storage)) localStorage.setItem(key, value);
    }
    window.__SYNTHETIC__ = synthetic;
  }, { storage, synthetic });
  if (desktop) await page.addInitScript(backend);
  await page.goto(origin);
  await page.locator(".sm-app").waitFor();
  return {
    page,
    problems,
    shot: (name) => page.screenshot({ path: join(out, `${name}.png`), animations: "disabled" }),
    /** 当前画面里有没有横向溢出，或被切掉又没有完整提示的文字。 */
    layout: () => page.evaluate(() => {
      const found = [];
      const wide = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      if (wide > 0) found.push(`整页横向溢出 ${wide}px`);
      for (const element of document.querySelectorAll(".sm-app *")) {
        const style = getComputedStyle(element);
        const over = element.scrollWidth - element.clientWidth;
        if (["auto", "scroll"].includes(style.overflowX) && over > 1 && !["PRE", "TEXTAREA"].includes(element.tagName)) found.push(`横向滚动 ${over}px：${element.className}`);
        if (element.closest(".sm-toasts, .sm-sr") || !element.getClientRects().length) continue;
        const box = element.getBoundingClientRect();
        if (box.width > 1 && box.right > innerWidth + 1 && !element.closest("svg")) found.push(`超出窗口 ${Math.round(box.right - innerWidth)}px：${element.className || element.tagName}`);
      }
      return [...new Set(found)];
    }),
    calls: (name) => page.evaluate((wanted) => window.__BACKEND__.calls.filter(([command]) => command === wanted).map(([, args]) => args), name),
    close: () => context.close(),
  };
}

const only = process.env.UI_ONLY ? new RegExp(process.env.UI_ONLY) : null;
const queue = flows.filter((flow) => !only || only.test(flow.name));
const results = [];
const started = Date.now();
async function worker() {
  for (let flow = queue.shift(); flow; flow = queue.shift()) {
    const sessions = [];
    const failures = [];
    try {
      await flow.run(async (options) => {
        const session = await open(options);
        sessions.push(session);
        return session;
      });
    } catch (error) {
      failures.push(error.message.split("\n").slice(0, 12).join("\n    "));
      await sessions.at(-1)?.page.screenshot({ path: join(out, `失败-${flow.name}.png`) }).catch(() => undefined);
    }
    for (const session of sessions) {
      failures.push(...session.problems);
      await session.close();
    }
    results.push({ name: flow.name, failures });
    console.log(`${failures.length ? "✖" : "✔"} ${flow.name}${failures.map((failure) => `\n    ${failure}`).join("")}`);
  }
}
await Promise.all(Array.from({ length: 4 }, worker));
await browser.close();
server.close();
const failed = results.filter((result) => result.failures.length).length;
console.log(`通过 ${results.length - failed}，失败 ${failed}，用时 ${Math.round((Date.now() - started) / 1000)} 秒；截图在 ${out}`);
process.exitCode = failed ? 1 : 0;
