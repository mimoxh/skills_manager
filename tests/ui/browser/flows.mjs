/** 每条流程在全新的页面和全新的合成数据上运行，互不影响。 */
import assert from "node:assert/strict";

const button = (scope, name, exact = true) => scope.getByRole("button", { name, exact });
// 详情与资源库任务现在是模态抽屉。返回列表后才能继续操作底层控件。
const closeDetail = async (page) => {
  const detail = page.locator(".sm-detail");
  if (await detail.isVisible()) {
    await page.keyboard.press("Escape");
    await detail.waitFor({ state: "detached" });
  }
};
const nav = async (page, view) => {
  await closeDetail(page);
  await page.locator(`[data-view="${view}"]`).click();
};
const dialog = (page) => page.locator(".sm-dialog").last();
const drawer = (page) => page.locator(".sm-drawer");
const ready = async (page) => {
  await page.locator("h1, .sm-split").first().waitFor();
  await page.waitForFunction(() => window.__BACKEND__.calls.some(([command]) => command === "preview_maintenance_skills"));
  await page.locator(".sm-bench .sm-spin").first().waitFor({ state: "detached" }).catch(() => undefined);
};
const start = async (open, options) => {
  const session = await open(options);
  await ready(session.page);
  return session;
};
const toast = (page, text) => page.locator(".sm-toast", { hasText: text }).first().waitFor();
const noLayoutIssue = async (session, where) => assert.deepEqual(await session.layout(), [], where);

/** 改分类只需要重读的 4 项，和用不着又最慢的几项。 */
const CATEGORY_READS = ["list_library_skills", "list_library_categories", "list_harness_category_links", "list_ai_classify_reviews"];
const HEAVY = ["get_library_sync_status", "list_library_installs", "list_local_edits", "preview_takeover_registration"];

const slowDown = (page, commands, ms) => page.evaluate(([list, wait]) => list.forEach((command) => { window.__BACKEND__.slow[command] = wait; }), [commands, ms]);
const reading = (page, command) => page.evaluate((name) => (window.__BACKEND__.running[name] ?? 0) > 0, command);

/** 等到没有命令在跑，而且一小段时间内没有新的。 */
const idle = (page) => page.evaluate(async () => {
  const { calls, running } = window.__BACKEND__;
  for (let seen = -1; seen !== calls.length || Object.values(running).some(Boolean);) {
    seen = calls.length;
    await new Promise((done) => setTimeout(done, 120));
  }
});

/** 做一件事，等后台也读完，返回这期间发出的命令。启动几秒后自动检查更新是定时的，不算在内。 */
const during = async (page, act) => {
  const before = await page.evaluate(() => window.__BACKEND__.calls.length);
  await act();
  await idle(page);
  const commands = await page.evaluate((from) => window.__BACKEND__.calls.slice(from).map(([command]) => command), before);
  return commands.filter((command) => command !== "check_app_update");
};

/** 从点下去到对话框消失的毫秒数。在页面里计时，不含测试框架自己的开销。 */
const closingTime = async (page, press) => {
  await page.evaluate(() => {
    window.__closed = new Promise((resolve) => {
      let pressed;
      document.addEventListener("click", () => { pressed = performance.now(); }, { capture: true, once: true });
      new MutationObserver((_, watch) => {
        if (pressed === undefined || document.querySelector(".sm-dialog")) return;
        watch.disconnect();
        resolve(performance.now() - pressed);
      }).observe(document.body, { childList: true, subtree: true });
    });
  });
  await press();
  return page.evaluate(() => window.__closed);
};

/** 当作已经过了一分钟：「刚刷新过」不再成立。 */
const aMinuteLater = (page) => page.evaluate(() => {
  const now = performance.now.bind(performance);
  performance.now = () => now() + 60_000;
});
const focusWindow = (page) => page.evaluate(() => window.dispatchEvent(new Event("focus")));

/** 打开 Skill 详情里的「改分类」。 */
const openTagging = async (page, skill) => {
  await nav(page, "skills");
  await page.locator(`[data-skill=${skill}]`).click();
  await idle(page);
  await button(page.locator(".sm-skill-head"), "更多操作").click();
  await page.getByRole("menuitem", { name: "改分类" }).click();
};

/** 四种窗口与明暗组合下逐页截图，检查溢出。 */
const COMBOS = [
  ["light-1280x820", { width: 1280, height: 820, storage: { "skills-manager.theme": "light" } }],
  ["dark-1280x820", { width: 1280, height: 820, storage: { "skills-manager.theme": "dark" } }],
  ["light-960x680", { width: 960, height: 680, storage: { "skills-manager.theme": "light" } }],
  ["dark-960x680", { width: 960, height: 680, storage: { "skills-manager.theme": "dark" } }],
];

const pages = COMBOS.map(([label, options]) => ({
  name: `逐页截图 ${label}`,
  async run(open) {
    const session = await start(open, options);
    const { page, shot } = session;
    const look = async (name) => {
      await noLayoutIssue(session, name);
      await shot(`${name}-${label}`);
    };
    await look("01-workbench");
    await button(page.locator(".sm-ask"), "批准…").click();
    await dialog(page).waitFor();
    await look("07-approve");
    await page.keyboard.press("Escape");
    await page.locator(".sm-bar .sm-btn").click();
    await drawer(page).getByRole("tab", { name: /^变更/ }).click();
    await look("06-change-center");
    for (const tab of ["待批准", "冲突", "记录"]) {
      await drawer(page).getByRole("tab", { name: new RegExp(`^${tab}`) }).click();
      await noLayoutIssue(session, `变更中心 ${tab}`);
    }
    await page.keyboard.press("Escape");
    await nav(page, "skills");
    await page.locator("[data-skill=pdf-tools]").click();
    await page.locator(".sm-detail .sm-targets li").first().waitFor();
    await look("02-skills");
    for (const tab of ["变体与版本", "验证与文件", "历史"]) {
      await page.getByRole("tab", { name: tab }).click();
      await page.waitForTimeout(80);
      await noLayoutIssue(session, `Skills ${tab}`);
    }
    for (const task of ["导入", "接管已有 Skill", "上游更新", "草稿", "AI 分类待审", "本机修改", "回收站与历史"]) {
      await closeDetail(page);
      if (task === "导入") await button(page, "导入").click();
      else {
        await button(page.locator(".sm-listbar"), "更多").click();
        await page.getByRole("menuitem", { name: new RegExp(`^${task}`) }).click();
      }
      await page.locator("[data-task]").waitFor();
      await page.waitForTimeout(80);
      await noLayoutIssue(session, `任务 ${task}`);
    }
    await nav(page, "mcp");
    await page.locator("[data-mcp=github]").waitFor();
    await look("03-mcp");
    await nav(page, "agents");
    await page.locator("[data-harness]").first().waitFor();
    await look("04-harness");
    await nav(page, "settings");
    await page.locator("[data-setting=legacy]").waitFor();
    await look("05-settings");
    await page.keyboard.press("Control+k");
    await page.locator(".sm-palette").waitFor();
    await look("09-palette");
  },
}));

const migration = COMBOS.map(([label, options]) => ({
  name: `迁移预览 ${label}`,
  async run(open) {
    const session = await open({ ...options, synthetic: { migration: "ready" } });
    const { page } = session;
    await page.getByRole("heading", { name: "把旧版数据迁移到新版资源库" }).waitFor();
    assert.equal((await session.calls("get_initial_data")).length, 0, "确认前不读取其他数据");
    assert.ok(await button(page, "确认迁移").isDisabled(), "同名的没选完不能确认");
    await page.locator("[data-conflict-group] summary").click();
    await noLayoutIssue(session, "迁移预览");
    await session.shot(`08-migration-${label}`);
    await page.getByRole("radio", { name: /作为新变体/ }).click();
    await button(page, "确认迁移").click();
    await page.waitForFunction(() => window.__BACKEND__.state.restarted);
    assert.deepEqual((await session.calls("confirm_migration"))[0], { previewId: "mig-demo:1", decisions: { "notes-2": "variant" } });
  },
}));

export const flows = [
  ...[false, true].map((mac) => ({
    name: `左岛收纳按钮与顶栏 ${mac ? "macOS" : "Windows"}`,
    async run(open) {
      const session = await start(open, { mac, width: 1440, height: 900 });
      const { page, shot, calls } = session;
      const bar = page.locator(".sm-bar");
      const brand = bar.locator(".sm-brand");
      const side = page.locator(".sm-side");
      const rail = side.locator(":scope > .sm-rail");
      const toggle = rail.locator("button[aria-expanded]");
      const shortcut = mac ? "Meta" : "Control";
      assert.equal(await page.title(), "Skills Manager");
      // 收纳按钮只在左岛顶部、工作台正上方；顶栏不再有。
      assert.equal(await bar.locator("button[aria-expanded]").count(), 0);
      assert.equal(await rail.count(), 1);
      assert.ok(await rail.evaluate((el) => el === el.parentElement.firstElementChild && el.nextElementSibling?.matches("nav.sm-nav")));
      assert.ok(await toggle.evaluate((el) => el.closest(".sm-bar") === null && el.closest(".sm-side") !== null));
      assert.ok((await toggle.boundingBox()).y < (await side.locator('[data-view="workbench"]').boundingBox()).y);
      // 顶栏：macOS 只留原生交通灯留白；Windows 保留品牌与 — □ ×。
      if (mac) {
        assert.equal(await brand.count(), 0);
        assert.ok(!(await bar.innerText()).includes("Skills Manager"));
      } else {
        assert.equal(await brand.innerText(), "Skills Manager");
        assert.equal(await brand.locator("svg").count(), 1);
        assert.deepEqual(await bar.locator(".sm-win button").evaluateAll((els) => els.map((el) => el.getAttribute("aria-label"))), ["最小化", "最大化", "关闭"]);
      }
      assert.equal(await bar.locator(".sm-win button").count(), mac ? 0 : 3);
      assert.equal(await bar.evaluate((el) => getComputedStyle(el).paddingLeft), mac ? "70px" : "4px");
      assert.equal(await side.locator(".sm-nav + .sm-sync:last-child").count(), 1);
      assert.equal(await toggle.getAttribute("aria-label"), "收起左侧栏");
      assert.equal(await toggle.getAttribute("aria-expanded"), "true");
      assert.ok((await toggle.getAttribute("title")).includes(mac ? "⌘B" : "Ctrl+B"));
      assert.equal((await side.boundingBox()).width, 222);
      await shot(mac ? "03-mac-expanded-light" : "01-win-expanded");
      await toggle.click();
      await page.locator('[data-rail="compact"]').waitFor();
      assert.equal(await toggle.getAttribute("aria-label"), "展开左侧栏");
      assert.equal(await toggle.getAttribute("aria-expanded"), "false");
      assert.equal((await side.boundingBox()).width, 70);
      assert.equal((await calls("plugin:window|start_dragging")).length, 0);
      await page.mouse.move(900, 10);
      await shot(mac ? "04-mac-compact-light" : "02-win-compact");
      await page.keyboard.press(shortcut + "+b");
      await page.locator('[data-rail="expanded"]').waitFor();
      for (const mod of ["Alt", "Shift"]) {
        await page.keyboard.press(shortcut + "+" + mod + "+b");
        assert.equal(await toggle.getAttribute("aria-expanded"), "true", mod);
      }
      const ignored = await page.evaluate((mac) => {
        const press = (target, isComposing = false) => target.dispatchEvent(new KeyboardEvent("keydown", {
          key: "b", ctrlKey: !mac, metaKey: mac, bubbles: true, cancelable: true, isComposing,
        }));
        return [press(document.body, true), ...["input", "textarea", "select", "div"].map((tag) => {
          const field = document.body.appendChild(document.createElement(tag));
          if (tag === "div") field.contentEditable = "true";
          const untouched = press(tag === "div" ? field.appendChild(document.createElement("span")) : field);
          field.remove();
          return untouched;
        })];
      }, mac);
      assert.ok(ignored.every(Boolean));
      await page.keyboard.press(shortcut + "+k");
      await page.locator(".sm-palette input").waitFor();
      await page.keyboard.press(shortcut + "+b");
      await page.keyboard.press("Escape");
      await page.locator(".sm-palette").waitFor({ state: "detached" });
      assert.equal(await toggle.getAttribute("aria-expanded"), "true");
      await page.keyboard.press(shortcut + "+b");
      await page.locator('[data-rail="compact"]').waitFor();
      await page.reload();
      await ready(page);
      assert.equal((await side.boundingBox()).width, 70);
      assert.equal(await toggle.getAttribute("aria-label"), "展开左侧栏");
      await noLayoutIssue(session, "紧凑左岛");
      if (mac) {
        const dark = await start(open, { mac, width: 1440, height: 900, storage: { "skills-manager.theme": "dark" } });
        await dark.page.locator('[data-theme="dark"]').waitFor();
        await dark.shot("05-mac-expanded-dark");
      }
    },
  })),
  {
    name: "左岛收纳按钮与工作台同轴，切换不跳动，留白不退化",
    async run(open) {
      const session = await start(open, { width: 1440, height: 900 });
      const { page } = session;
      const toggle = page.locator(".sm-side .sm-rail button[aria-expanded]");
      const measure = () => page.evaluate(() => {
        const box = (el) => {
          const b = el.getBoundingClientRect();
          return { x: b.x, y: b.y, width: b.width, height: b.height, bottom: b.bottom, cx: b.x + b.width / 2, cy: b.y + b.height / 2 };
        };
        const side = document.querySelector(".sm-side");
        const rail = side.querySelector(":scope > .sm-rail");
        const button = rail.querySelector("button[aria-expanded]");
        const icon = (root) => box(root.querySelector("svg"));
        const views = Object.fromEntries([...side.querySelectorAll(".sm-nav [data-view]")].map((view) => [view.dataset.view, { button: box(view), icon: icon(view) }]));
        const sync = side.querySelector(".sm-sync");
        const text = sync.querySelector(".sm-grow");
        const syncStyle = getComputedStyle(sync);
        const sideStyle = getComputedStyle(side);
        return {
          side: box(side), rail: box(rail), toggle: box(button), toggleIcon: icon(button), views,
          sync: box(sync), syncText: text.getClientRects().length ? box(text) : null,
          syncBorderTop: parseFloat(syncStyle.borderTopWidth), syncPaddingTop: parseFloat(syncStyle.paddingTop),
          sidePaddingTop: parseFloat(sideStyle.paddingTop), sideBorderTop: parseFloat(sideStyle.borderTopWidth),
        };
      });
      const near = (actual, expected, message) => assert.ok(Math.abs(actual - expected) < 0.01, `${message}：${actual} ≠ ${expected}`);
      const check = async (state) => {
        const m = await measure();
        near(m.side.width, state === "expanded" ? 222 : 70, `${state} 左岛宽`);
        near(m.toggleIcon.cx, m.views.workbench.icon.cx, `${state} 收纳按钮与工作台图标同轴`);
        for (const [view, box] of Object.entries(m.views)) near(m.toggleIcon.cx, box.icon.cx, `${state} 收纳按钮与 ${view} 图标同轴`);
        if (state === "compact") near(m.toggleIcon.cx, m.side.x + m.side.width / 2, "紧凑态收纳按钮与左岛中线重合");
        const gap = m.views.workbench.button.y - m.toggle.bottom;
        assert.ok(gap >= 6 && gap <= 10, `${state} 收纳按钮底边到工作台顶边应为 6–10px：${gap}`);
        near(gap, 8, `${state} 收纳按钮底边到工作台顶边`);
        near(m.toggle.y - m.side.y, m.sideBorderTop + m.sidePaddingTop, `${state} 顶部留白`);
        near(m.sync.y - m.views.settings.button.bottom, 12, `${state} 设置底边到分割线`);
        near(m.syncBorderTop, 1, `${state} 分割线宽`);
        near(m.syncPaddingTop, 12, `${state} 分割线到同步行`);
        if (m.syncText) near(m.syncText.y - (m.sync.y + m.syncBorderTop), 12, `${state} 同步行文字顶边到分割线`);
        near(m.side.y + m.side.height - m.sideBorderTop - m.sync.bottom, 14, `${state} 同步行到左岛底边`);
        return m;
      };
      const expanded = await check("expanded");
      await toggle.click();
      await page.locator('[data-rail="compact"]').waitFor();
      const compact = await check("compact");
      for (const [label, before, after] of [
        ["收纳按钮图标", expanded.toggleIcon, compact.toggleIcon],
        ["工作台图标", expanded.views.workbench.icon, compact.views.workbench.icon],
      ]) {
        near(after.cx - before.cx, 0, `${label}切换横向偏移`);
        near(after.cy - before.cy, 0, `${label}切换纵向偏移`);
      }
      // 绝对坐标：窗口 1440×900 时左岛在 x=10，收纳按钮与导航图标中心都在 x=45。
      assert.deepEqual([expanded.toggle.x, expanded.toggleIcon.cx, expanded.views.workbench.icon.cx], [30, 45, 45]);
      assert.deepEqual([compact.toggle.x, compact.toggleIcon.cx, compact.views.workbench.icon.cx], [30, 45, 45]);
      await noLayoutIssue(session, "收纳按钮对齐");
    },
  },
  {
    name: "迁移预览在 Mac 桌面为交通灯留位，不显示窗控和侧栏开关",
    async run(open) {
      const { page } = await open({ mac: true, synthetic: { migration: "ready" } });
      const bar = page.locator(".sm-bar");
      await bar.getByText("Skills Manager").waitFor();
      assert.equal(await bar.evaluate((el) => getComputedStyle(el).paddingLeft), "80px");
      assert.equal(await bar.locator("button").count(), 0);
    },
  },
  {
    name: "普通 Mac 浏览器顶栏不留交通灯空位，左岛仍可收纳",
    async run(open) {
      const { page } = await open({ mac: true, desktop: false });
      await page.locator(".sm-brand").waitFor();
      assert.equal(await page.locator(".sm-win").count(), 0);
      assert.equal(await page.locator(".sm-bar").evaluate((el) => getComputedStyle(el).paddingLeft), "4px");
      const toggle = page.locator(".sm-side .sm-rail button[aria-expanded]");
      assert.equal(await toggle.getAttribute("aria-label"), "收起左侧栏");
      await toggle.click();
      await page.locator('[data-rail="compact"]').waitFor();
      assert.equal(await toggle.getAttribute("aria-label"), "展开左侧栏");
    },
  },
  ...pages,
  ...migration,
  {
    name: "悬浮左栏、背景与明暗偏好跨重载保留，首屏仍为工作台",
    async run(open) {
      const session = await start(open, { scheme: "dark" });
      const { page } = session;
      const app = page.locator(".sm-app");
      const side = page.locator(".sm-side");
      const choose = (name) => page.getByRole("radio", { name, exact: true }).click();
      await page.locator('[data-view=workbench][aria-current=page]').waitFor();
      assert.equal(await app.evaluate((root) => getComputedStyle(root).backgroundColor), "rgb(255, 255, 255)");
      assert.equal(await side.evaluate((el) => getComputedStyle(el).borderRadius), "20px");
      const rail = await side.boundingBox();
      const sheet = await page.locator(".sm-sheet").boundingBox();
      assert.deepEqual([rail.x, sheet.x - rail.x - rail.width, rail.y, rail.height], [10, 10, sheet.y, sheet.height]);
      await nav(page, "settings");
      await choose("深色");
      assert.equal(await app.evaluate((root) => getComputedStyle(root).backgroundColor), "rgb(36, 38, 42)");
      await choose("紧凑");
      for (const [label, background] of [["柔和渐变", "gradient"], ["内置壁纸", "wallpaper"], ["纯色", "solid"]]) {
        await choose(label);
        await page.reload();
        await ready(page);
        await page.locator('[data-view=workbench][aria-current=page]').waitFor();
        assert.equal(await app.getAttribute("data-background"), background);
        assert.equal(await app.getAttribute("data-theme"), "dark");
        assert.equal((await side.boundingBox()).width, 70);
        assert.equal(await app.evaluate((root) => getComputedStyle(root).backgroundImage === "none"), background === "solid");
        await nav(page, "settings");
      }
      await choose("展开");
      await choose("浅色");
      await choose("内置壁纸");
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-transparency", value: "reduce" }] });
      // 媒体查询先于计算样式生效，等玻璃和壁纸都完成回退。
      await page.waitForFunction(() =>
        matchMedia("(prefers-reduced-transparency: reduce)").matches &&
        getComputedStyle(document.querySelector(".sm-side")).backdropFilter === "none" &&
        getComputedStyle(document.querySelector(".sm-app")).backgroundImage === "none",
      );
      assert.equal(await side.evaluate((el) => getComputedStyle(el).backdropFilter), "none");
      assert.equal(await app.evaluate((el) => getComputedStyle(el).backgroundImage), "none");
      await noLayoutIssue(session, "外观设置");
    },
  },
  {
    name: "详情在宽窄窗口均按需从右侧弹出，MCP 配置仅供查看",
    async run(open) {
      const session = await start(open);
      const { page } = session;
      for (const width of [1440, 960]) {
        await page.setViewportSize({ width, height: 680 });
        await nav(page, "skills");
        const row = page.locator("[data-skill=pdf-tools]");
        await row.waitFor();
        assert.equal(await page.locator(".sm-detail").count(), 0);
        await row.click();
        const detail = page.locator(".sm-detail");
        await detail.locator(".sm-skill-head").waitFor();
        const box = await detail.boundingBox();
        assert.equal(box.x + box.width, width - 10);
        await noLayoutIssue(session, "详情抽屉");
        await closeDetail(page);
        assert.ok(await row.evaluate((el) => document.activeElement === el));
      }
      await nav(page, "mcp");
      await page.locator("[data-mcp=github] .sm-card-link").click();
      await dialog(page).locator("pre").waitFor();
      assert.equal(await dialog(page).locator("input, textarea, [contenteditable=true]").count(), 0);
      assert.ok(!(await page.content()).includes("synthetic-secret"));
    },
  },
  {
    name: "接管 → 登记 → 已管理：接管后如实显示未登记，全部登记后才算资源库管理",
    async run(open) {
      const session = await start(open);
      const { page, calls, shot } = session;
      await nav(page, "skills");
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /^接管已有 Skill/ }).click();
      await page.locator("[data-adopt=h1]").click();
      await button(page, "接管所选 1 个").click();
      await toast(page, "已接管 quick-notes");
      const panel = page.locator("[data-task] [data-register]");
      await panel.getByText("Claude Code 里的 quick-notes").waitFor();
      assert.equal((await calls("confirm_takeover_registration")).length, 0, "接管不会顺带登记");
      await noLayoutIssue(session, "接管后的登记入口");
      await shot("11-register-after-adopt-light-1280x820");

      const row = page.locator("[data-skill=quick-notes]");
      await closeDetail(page);
      await row.getByText("已安装，未登记").waitFor();
      await row.click();
      const tool = page.locator(".sm-detail [data-tool=claudeCode]");
      await tool.getByText("已安装，未登记").waitFor();
      assert.equal(await button(tool, "安装").count(), 0, "已在磁盘上，不再显示安装");
      await button(tool, "登记").waitFor();

      await closeDetail(page);
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /^接管已有 Skill/ }).click();
      await button(panel, "全部登记 1 项").click();
      await button(dialog(page), "确认执行 1 项").click();
      await toast(page, "已执行 1 项变更");
      const [sent] = await calls("confirm_takeover_registration");
      assert.match(sent.previewId, /^tr-/);
      assert.deepEqual([sent.select, sent.deselect], [["quick-notes@claudeCode#quick-notes"], []]);
      await closeDetail(page);
      await row.click();
      await tool.getByText(/^已管理 · v1\.0\.0/).waitFor();
      assert.equal(await row.getByText("未登记").count(), 0);
    },
  },
  {
    name: "链接副本：显示外部链接、只读，不给安装按钮，也不算待登记",
    async run(open) {
      const session = await start(open);
      const { page, shot } = session;
      await nav(page, "skills");
      await page.locator("[data-skill=chart-studio]").click();
      const tool = page.locator(".sm-detail [data-tool=codex]");
      await tool.getByText("外部链接，只读", { exact: true }).waitFor();
      await tool.getByText(/不登记，原件和链接保持不变/).waitFor();
      for (const name of ["安装", "登记", "去接管"]) assert.equal(await button(tool, name).count(), 0, name);
      await noLayoutIssue(session, "链接副本");
      await shot("12-linked-copy-light-1280x820");
      await closeDetail(page);
      await page.locator(".sm-bar .sm-btn").click();
      await drawer(page).getByRole("tab", { name: /^变更/ }).click();
      await drawer(page).locator("[data-change]").first().waitFor();
      assert.equal(await drawer(page).locator("[data-register]").count(), 0, "外部链接不会变成待登记");
    },
  },
  {
    name: "未接管：资源库没有的单独成组并给出接管入口，工具卡和工作台都不说一致",
    async run(open) {
      const session = await start(open, { synthetic: { machine: true } });
      const { page, shot, calls } = session;
      await page.getByRole("button", { name: /^Codex，\d+ 个 Skill，其中 1 个未接管/ }).waitFor();
      assert.equal(await page.getByText(/和资源库一致/).count(), 0);
      assert.equal(await page.locator(".sm-flow").getByText(/MiMo|Orca Bot/).count(), 0, "只读的不进安装图");

      await nav(page, "agents");
      const codex = page.locator('[data-harness="codex:1"]');
      await codex.getByText(/^\d+ 个 Skill · /).waitFor();
      const [shown] = (await codex.getByText(/^\d+ 个 Skill · /).textContent()).match(/^\d+/);
      await button(codex, "Codex 的操作").click();
      await page.getByRole("menuitem", { name: "查看装了什么" }).click();
      assert.equal(await dialog(page).locator("[data-at]").count(), Number(shown), "卡片上的数字就是清单里的条数");
      await dialog(page).locator('[data-at="plain-words"]').getByText("未接管").waitFor();
      await dialog(page).locator('[data-at="web-clipper"]').getByText("共享目录").waitFor();
      await noLayoutIssue(session, "工具里装了什么");
      await shot("30-tool-detail-machine-light-1280x820");
      await button(dialog(page), "知道了").click();
      await nav(page, "workbench");
      await page.getByRole("button", { name: new RegExp(`^Codex，${shown} 个 Skill`) }).waitFor();

      await nav(page, "skills");
      const group = page.locator("[data-group=unmanaged]");
      await group.getByText("未接管").first().waitFor();
      const row = group.locator('[data-unmanaged="plain-words"]');
      await row.getByText("共享目录、Claude Code").waitFor();
      await group.scrollIntoViewIfNeeded();
      await noLayoutIssue(session, "未接管的一组");
      await shot("31-unmanaged-light-1280x820");
      assert.equal((await calls("take_over_harness_skills")).length, 0, "不自动接管");
      await button(group, "去接管").click();
      await page.locator("[data-adopt=h2]").waitFor();
      await page.locator("[data-adopt=h2]").getByText("外部链接，只读").waitFor();
      assert.equal(await page.locator("[data-adopt=h3]").count(), 0, "只有外部链接的不列为待接管");
      await page.locator("[data-adopt=h5]").click();
      await button(page, "接管所选 1 个").click();
      await toast(page, "工具里的是外部链接，继续只读显示");
    },
  },
  {
    name: "系统自带、应用内置和 Bot 私有：默认折叠，不计入主计数，展开后只读",
    async run(open) {
      const session = await start(open, { synthetic: { machine: true } });
      const { page, shot } = session;
      await nav(page, "skills");
      const group = page.locator("[data-group=readonly]");
      await group.getByText("系统与应用内置").waitFor();
      assert.equal(await group.getByText("mimo-engine-1", { exact: true }).isVisible(), false, "默认折叠");
      await group.locator("summary").first().click();
      await group.getByText("mimo-engine-1", { exact: true }).waitFor();
      await group.getByText("imagegen", { exact: true }).waitFor();
      assert.equal(await group.getByRole("button").count(), 0, "只读，没有任何操作");
      await noLayoutIssue(session, "系统与应用内置");

      await nav(page, "agents");
      await page.getByRole("heading", { name: "8 个工具" }).waitFor();
      assert.equal(await page.locator('.sm-cards [data-harness="xiaomiMimo:1"], .sm-cards [data-harness^="orcaBots"]').count(), 0);
      const readonly = page.locator("[data-readonly]");
      await readonly.getByText("小米 MiMo 桌面版").waitFor();
      await readonly.getByText("Orca Bot: release-notes").waitFor();
      assert.equal(await readonly.getByText("mimo-engine-1", { exact: true }).isVisible(), false);
      await page.getByText("已检测到桌面端，未发现本地 Skills 目录").first().waitFor();
      await page.locator('[data-harness="devin:1"]').getByText(/不在 Devin 实际扫描路径/).waitFor();
      const codexCard = page.locator('[data-harness="codex:1"]');
      const shared = page.locator("[data-shared-root]");
      await shared.getByText(/供 Codex、Cursor 读取/).waitFor();
      await codexCard.getByText(/，1 个 Skill 未接管/).waitFor();
      await noLayoutIssue(session, "只读目录与共享目录");
      await shared.scrollIntoViewIfNeeded();
      await shot("32-readonly-light-1280x820");
      await button(page, "添加工具").click();
      assert.equal(await dialog(page).getByText(/MiMo 桌面版|Orca Bot/).count(), 0);
    },
  },
  {
    name: "共享目录：安装和移除前列出全部受影响的工具，确认后只执行一次",
    async run(open) {
      const session = await start(open, { synthetic: { machine: true } });
      const { page, calls, shot } = session;
      await nav(page, "skills");
      await page.locator("[data-skill=data-clean]").click();
      const tool = (target) => page.locator(`.sm-detail [data-tool=${target}]`);
      await button(tool("codex"), "安装").click();
      await tool("codex").getByText("待确认安装").waitFor();
      await tool("cursor").getByText("待确认安装").waitFor();
      await button(tool("codex"), "去确认").click();
      const row = drawer(page).locator('[data-change="skill:data-clean|data-clean@codex"]');
      await row.getByText("会影响：Codex、Cursor、OpenCode（已隐藏）").waitFor();
      // 只留这一项：先记下其余已勾的，再逐个取消。
      const keys = await drawer(page).locator("[data-change]:has([role=checkbox][aria-checked=true])").evaluateAll((rows) => rows.map((row) => row.dataset.change));
      for (const key of keys.filter((item) => !item.startsWith("skill:data-clean"))) await drawer(page).locator(`[data-change="${key}"] [role=checkbox]`).click();
      await drawer(page).getByRole("button", { name: /^执行所选 1 项/ }).click();
      const box = dialog(page);
      await box.getByText(/改的是多个工具共用的目录/).waitFor();
      for (const name of ["Codex", "Cursor", "OpenCode（已隐藏）"]) await box.locator("[data-affected]").getByText(name, { exact: true }).waitFor();
      assert.equal((await calls("confirm_distribution")).length, 0, "确认前不写入");
      await noLayoutIssue(session, "共享目录影响清单");
      await shot("33-shared-install-light-1280x820");
      await button(box, "确认执行 1 项").click();
      await toast(page, "已执行 1 项变更");
      assert.equal((await calls("confirm_distribution")).length, 1);
      await page.keyboard.press("Escape");
      for (const target of ["codex", "cursor"]) await tool(target).getByText(/^已管理（共享目录） · v0\.9\.2/).waitFor();

      await button(tool("cursor"), "Cursor 的操作").click();
      await page.getByRole("menuitem", { name: "从共享目录移除…" }).click();
      await button(tool("cursor"), "去确认").click();
      await drawer(page).getByRole("checkbox", { name: "移除 data-clean" }).click();
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      for (const name of ["Codex", "Cursor", "OpenCode（已隐藏）"]) await box.locator("[data-affected]").getByText(name, { exact: true }).waitFor();
      await shot("34-shared-remove-light-1280x820");
      await button(box, "移除并执行 1 项").click();
      await toast(page, "已执行 1 项变更");
      assert.equal((await calls("confirm_distribution")).length, 2);
      await page.keyboard.press("Escape");
      for (const target of ["codex", "cursor"]) await button(tool(target), "安装").waitFor();
    },
  },
  {
    name: "失效记录：列出 18 条，确认后先备份再清理，不自动删除",
    async run(open) {
      const session = await start(open, { synthetic: { machine: true } });
      const { page, calls, shot } = session;
      await nav(page, "agents");
      const panel = page.locator("[data-stale]");
      await panel.getByText("18 条旧安装记录已失效").waitFor();
      assert.equal((await calls("clean_stale_records")).length, 0, "绝不自动删除");
      await button(panel, "查看并清理…").click();
      const box = dialog(page);
      assert.equal(await box.locator("[data-stale-record]").count(), 18);
      await box.getByText("记录已失效").first().waitFor();
      await box.getByText(/先备份 state\.json/).waitFor();
      await noLayoutIssue(session, "失效记录");
      await shot("35-stale-records-light-1280x820");
      await button(box, "取消").click();
      assert.equal((await calls("clean_stale_records")).length, 0);
      await button(panel, "查看并清理…").click();
      await button(box, "备份并清理 18 条").click();
      await toast(page, "已清理 18 条失效记录");
      await toast(page, "state.json");
      const sent = await calls("clean_stale_records");
      assert.equal(sent.length, 1);
      assert.match(sent[0].previewId, /^st-/);
      assert.equal(sent[0].select.length, 18);
      await panel.waitFor({ state: "detached" });
    },
  },
  {
    name: "安装记录读取失败：说读取失败，不说未安装，也不给安装按钮",
    async run(open) {
      const { page } = await start(open, { synthetic: { installsError: "library-installs.json 损坏" } });
      await page.locator(".sm-flow .sm-f-err").first().waitFor();
      await nav(page, "skills");
      const row = page.locator("[data-skill=pdf-tools]");
      await row.getByText("读取失败").waitFor();
      assert.equal(await page.locator(".sm-rows").getByText("未安装").count(), 0);
      await row.click();
      await page.locator(".sm-detail").getByText(/library-installs\.json 损坏/).waitFor();
      assert.equal(await button(page.locator(".sm-detail"), "安装").count(), 0);
      await nav(page, "agents");
      await page.locator('[data-harness="codex:1"]').getByText("安装记录读取失败").or(page.locator('[data-harness="codex:1"]').getByText(/项变更待执行/)).first().waitFor();
    },
  },
  {
    name: "迁移备份失败只显示原因，不进入主界面",
    async run(open) {
      const { page, calls } = await open({ synthetic: { migration: "error" } });
      await page.getByText("磁盘已满").waitFor();
      assert.equal(await button(page, "确认迁移").count(), 0);
      assert.equal((await calls("get_initial_data")).length, 0);
      await button(page, "取消并退出").click();
      await page.waitForFunction(() => window.__BACKEND__.state.closed);
    },
  },
  {
    name: "批准高危变更：先看完整命令，再点一次才执行",
    async run(open) {
      const { page, calls } = await start(open);
      const ask = page.locator(".sm-ask");
      await ask.getByText("更新 Codex 里 MCP 服务「filesystem」的启动配置").waitFor();
      await button(ask, "批准…").click();
      const box = dialog(page);
      const text = await box.innerText();
      assert.match(text, /npx -y @modelcontextprotocol\/server-filesystem C:\\Users\\demo\\Notes/);
      assert.match(text, /npx -y @modelcontextprotocol\/server-filesystem C:\\Users\\demo --allow-write/);
      assert.match(text, /config\.toml/);
      assert.equal(await page.evaluate(() => document.activeElement.textContent), "先不处理", "默认焦点不在批准上");
      assert.equal((await calls("approve_change_request")).length, 0);
      await button(box, "查看完整预览").click();
      await box.getByText('"previewId": "mp-demo"').waitFor();
      await button(box, "先不处理").click();
      assert.equal((await calls("approve_change_request")).length, 0);
      await button(ask, "批准…").click();
      await button(dialog(page), "批准并执行").click();
      await toast(page, "已批准并执行");
      assert.deepEqual(await calls("approve_change_request"), [{ id: "7f3a91c2d4e5" }]);

      // 第二条是导入：权限声明前后和文件清单都要列出，再拒绝。
      await ask.getByText("把 k8s-runbook 1.5.0 加入资源库").waitFor();
      await button(ask, "批准…").click();
      const second = await dialog(page).innerText();
      for (const part of ["allowed-tools: Read, Grep", "Bash(kubectl:*)", "+ scripts/drain.sh", "- scripts/old.sh", "references/cluster.md", "<hidden:hooks>"]) assert.ok(second.includes(part), `批准框里应有 ${part}`);
      await page.keyboard.press("Escape");
      await button(ask, "拒绝").click();
      await toast(page, "已拒绝，未做任何改动");
      await ask.waitFor({ state: "detached" });
    },
  },
  {
    name: "打开批准框时来了新申请：框里的内容和要批准的编号都不变",
    async run(open) {
      const { page, calls } = await start(open);
      await button(page.locator(".sm-ask"), "批准…").click();
      await page.evaluate(() => {
        const { requests } = window.__BACKEND__;
        requests.unshift({ ...requests[0], id: "ffffffffffff", summary: "后来的申请", createdAt: new Date().toISOString() });
      });
      await page.waitForFunction((seen) => window.__BACKEND__.calls.filter(([name]) => name === "list_change_requests").length > seen, (await calls("list_change_requests")).length, { timeout: 8000 });
      await page.waitForTimeout(100);
      await page.locator(".sm-ask").getByText("1 / 3").or(page.locator(".sm-ask").getByText("2 / 3")).waitFor();
      assert.ok(!(await dialog(page).innerText()).includes("后来的申请"));
      await button(dialog(page), "批准并执行").click();
      await toast(page, "已批准并执行");
      assert.deepEqual(await calls("approve_change_request"), [{ id: "7f3a91c2d4e5" }]);
    },
  },
  {
    name: "局部更新不动别处的勾选",
    async run(open) {
      const { page } = await start(open);
      const chip = page.locator(".sm-pick", { hasText: "安装 k8s-runbook" });
      await chip.click();
      assert.equal(await chip.getAttribute("aria-checked"), "false");
      await nav(page, "skills");
      await page.locator("[data-skill=pdf-tools]").click();
      await button(page, "更新 2 处").click();
      await button(dialog(page), "确认执行 2 项").click();
      await toast(page, "已执行 2 项变更");
      await nav(page, "workbench");
      assert.equal(await chip.getAttribute("aria-checked"), "false", "取消过的勾选要保留");
    },
  },
  {
    name: "执行所选：移除默认不勾，勾了要红色确认，可只执行其余",
    async run(open) {
      const { page, calls } = await start(open);
      const chip = (text) => page.locator(".sm-pick", { hasText: text });
      assert.equal(await chip("移除 prompt-kit").getAttribute("aria-checked"), "false");
      assert.equal(await chip("安装 k8s-runbook").getAttribute("aria-checked"), "true");
      await chip("移除 prompt-kit").click();
      await page.getByRole("button", { name: /^执行所选/ }).click();
      const box = dialog(page);
      await box.getByText("从 Codex 移除 v0.3.0").waitFor();
      assert.equal(await box.locator(".sm-b-red").count(), 1);
      assert.equal((await calls("confirm_link_distribution")).length, 0, "确认前不写入");
      await box.getByRole("button", { name: /^只执行其余/ }).click();
      await toast(page, "已执行");
      const [link] = await calls("confirm_link_distribution");
      assert.ok(!link.select.includes("prompt-kit@codex"), "没确认的移除不执行");
      assert.ok(await page.evaluate(() => window.__BACKEND__.installs.some((item) => item.skill === "prompt-kit" && item.target === "codex")));
      await chip("移除 prompt-kit").click();
      await page.getByRole("button", { name: /^执行所选/ }).click();
      await dialog(page).getByRole("button", { name: /^移除并执行/ }).click();
      await page.waitForFunction(() => !window.__BACKEND__.installs.some((item) => item.skill === "prompt-kit" && item.target === "codex"));
    },
  },
  {
    name: "一个来源的预览失效：不写入它，其他来源照常，并说明原因",
    async run(open) {
      const { page, calls } = await start(open);
      await page.evaluate(() => (window.__BACKEND__.state.staleLink = true));
      await page.getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "没有写入。清单已刷新");
      const [update] = await calls("confirm_install_versions");
      assert.match(update.previewId, /^vp-/);
      assert.ok(!(await page.evaluate(() => window.__BACKEND__.installs.some((item) => item.skill === "k8s-runbook" && item.target === "codex"))), "失效的那份没有写入");
    },
  },
  {
    name: "Skills 开关只入队：安装、多来源单选、变体选择、撤回",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "skills");
      await page.locator("[data-skill=meeting-notes]").click();
      for (const tool of ["codex", "trae"]) {
        await button(page.locator(`.sm-detail [data-tool=${tool}]`), "安装").click();
        await page.locator(`.sm-detail [data-tool=${tool}]`).getByText("待确认安装").waitFor();
      }
      assert.equal((await calls("confirm_distribution")).length, 0, "点安装不直接写入");
      assert.deepEqual((await calls("preview_distribution")).at(-1).targets, ["codex", "trae"]);
      await button(page.locator(".sm-detail [data-tool=trae]"), "去确认").click();
      const clash = drawer(page).getByRole("radiogroup", { name: /meeting-notes 用哪个来源/ });
      await clash.waitFor();
      assert.ok(await drawer(page).getByRole("button", { name: /^执行所选/ }).isEnabled(), "没选中的来源不挡住别的");
      await clash.locator('[data-change="skill:meeting-notes|meeting-notes@trae"] [role=radio]').click();
      assert.equal(await clash.locator('[aria-checked="true"]').count(), 1);
      await clash.locator('[data-change="skill:meeting-notes|meeting-notes@codex"] [role=radio]').click();
      assert.equal(await clash.locator('[aria-checked="true"]').count(), 1, "同一目录只能选一个");
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "已执行");
      const [confirmed] = await calls("confirm_distribution");
      assert.deepEqual([confirmed.select, confirmed.targets], [["meeting-notes@codex"], ["codex", "trae"]]);
      assert.match(confirmed.previewId, /^dp-/);

      await page.keyboard.press("Escape");
      await closeDetail(page);
      await page.locator("[data-skill=pdf-tools]").click();
      const trae = page.locator(".sm-detail [data-tool=trae]");
      await button(trae, "安装").click();
      await button(trae, "去确认").click();
      await drawer(page).getByLabel(/pdf-tools 在 Trae 用哪个变体/).selectOption("lite");
      await drawer(page).locator('[data-change="skill:pdf-tools|pdf-tools@trae"] [role=checkbox]').waitFor();
      assert.deepEqual((await calls("preview_distribution")).at(-1).choices, { trae: "lite" });
      await button(drawer(page).locator('[data-change="skill:pdf-tools|pdf-tools@trae"]'), "撤回").click();
      await page.keyboard.press("Escape");
      await button(trae, "安装").waitFor();
    },
  },
  {
    name: "从工具移除 Skill：入队且默认不勾；固定版本也走变更中心",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "skills");
      await page.locator("[data-skill=sql-helper]").click();
      const row = page.locator(".sm-detail [data-tool=cursor]");
      await button(row, "Cursor 的操作").click();
      await page.getByRole("menuitem", { name: "从 Cursor 移除…" }).click();
      await row.getByText("待确认移除").waitFor();
      await button(row, "去确认").click();
      const change = drawer(page).locator('[data-change="skill:sql-helper|sql-helper@cursor"] [role=checkbox]');
      assert.equal(await change.getAttribute("aria-checked"), "false");
      assert.ok(await page.evaluate(() => window.__BACKEND__.installs.some((item) => item.skill === "sql-helper" && item.target === "cursor")));
      await page.keyboard.press("Escape");
      const claude = page.locator(".sm-detail [data-tool=claudeCode]");
      await claude.getByText("已固定").waitFor();
      await button(claude, "Claude Code 的操作").click();
      await page.getByRole("menuitem", { name: "换成其他版本…" }).click();
      await dialog(page).getByLabel("版本").selectOption({ label: "v1.3.0" });
      await button(dialog(page), "回退到此版本").click();
      await claude.getByText("待确认回退").waitFor();
      assert.deepEqual((await calls("preview_install_versions")).at(-1), { operation: "rollback", skills: ["sql-helper"], targets: ["claudeCode"], version: "1.3.0", revision: null, previewId: null, select: [], deselect: [] });
    },
  },
  {
    name: "MCP 开关入队，本机路径显示实际值，密钥只有占位",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "mcp");
      await page.getByText("Claude 的 MCP 配置位置还没核实，先不写入。").waitFor();
      await page.locator('[data-place="github=cursor"]').waitFor();
      assert.equal(await page.locator('[data-place="github=claude"]').count(), 0, "不可写的工具不出现在写入目标里");
      const files = page.locator("[data-mcp=filesystem]");
      await files.getByText("C:\\Users\\demo\\Notes").waitFor();
      await page.locator("[data-mcp=github]").getByText("已存进本机钥匙串").waitFor();
      await page.locator('[data-place="github=custom:team-1"]').click();
      await page.locator('[data-place="github=codex"]').click();
      await page.getByText("改了 2 处写入目标").waitFor();
      await button(page, "预览更改").click();
      const add = drawer(page).locator('[data-change="mcp:wanted|github@custom:team-1"] [role=checkbox]');
      const remove = drawer(page).locator('[data-change="mcp:wanted|github@codex"] [role=checkbox]');
      assert.deepEqual([await add.getAttribute("aria-checked"), await remove.getAttribute("aria-checked")], ["true", "false"]);
      assert.deepEqual((await calls("preview_mcp_distribution")).filter((args) => args.removes.length).at(-1), { targets: ["github=custom:team-1"], removes: ["github=codex"] });
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "已执行");
      const confirmed = (await calls("confirm_mcp_distribution"))[0];
      assert.deepEqual([confirmed.targets, confirmed.removes, confirmed.select], [["github=custom:team-1"], ["github=codex"], []]);
      await page.keyboard.press("Escape");
      await page.getByText("改了 1 处写入目标").waitFor();
    },
  },
  {
    name: "补填密钥：只提交一次，页面和输入框里都不再出现",
    async run(open) {
      const { page, calls } = await start(open);
      const secret = "synthetic-secret-value-42";
      await nav(page, "mcp");
      const card = page.locator("[data-mcp=postgres]");
      await card.getByText("缺密钥").waitFor();
      assert.ok(await card.locator('[data-place="postgres=codex"]').isDisabled());
      const input = card.getByLabel("密钥 env.DATABASE_URI");
      assert.equal(await input.getAttribute("type"), "password");
      await input.fill(secret);
      await button(card, "保存").click();
      await toast(page, "postgres 已补填");
      assert.deepEqual(await calls("fill_library_mcp_server"), [{ name: "postgres", secrets: { "env.DATABASE_URI": secret }, localPaths: {} }]);
      assert.ok(!(await page.content()).includes(secret));
      assert.ok(!(await page.evaluate(() => [...document.querySelectorAll("input")].map((item) => item.value).join("|"))).includes(secret));
      assert.ok(await card.locator('[data-place="postgres=codex"]').isEnabled());
      await button(card, "postgres 的操作").click();
      await page.getByRole("menuitem", { name: "查看 JSON" }).click();
      await dialog(page).getByText("<secret:env.DATABASE_URI>").waitFor();
    },
  },
  {
    name: "Harness：分类写在卡片上，Claude 标明 MCP 待核实，标签与自定义工具验收",
    async run(open) {
      const { page, calls, shot } = await start(open);
      await nav(page, "agents");
      const cursor = page.locator('[data-harness="cursor:1"]');
      await cursor.getByText(/\d+ 个 MCP/).waitFor();
      await page.locator('[data-harness="claude:1"]').getByText("MCP 待核实").waitFor();
      const team = page.locator('[data-harness="team-1"]');
      for (const tag of ["工作", "试用"]) await team.getByLabel("本机标签").getByText(tag).waitFor();
      await cursor.locator('[data-link="cursor=数据"]').click();
      await page.waitForFunction(() => window.__BACKEND__.links.cursor.includes("数据"));
      await cursor.getByText(/项变更待执行/).waitFor();
      await button(team, "团队终端 的操作").click();
      await page.getByRole("menuitem", { name: "查看内容与验收" }).click();
      const check = dialog(page).getByRole("region", { name: "人工验收" });
      await check.getByText("确认列表里有要验收的 Skill").waitFor();
      await check.getByLabel("备注（可以不填）").fill("看到了");
      await button(check, "记录通过").click();
      await check.getByText("看到了").waitFor();
      await shot("10-custom-acceptance-light-1280x820");
      assert.equal((await calls("record_harness_verification"))[0].agentId, "team-1");
      await page.keyboard.press("Escape");
      await button(team, "团队终端 的操作").click();
      await page.getByRole("menuitem", { name: "编辑…" }).click();
      await dialog(page).getByLabel(/^标签/).fill("工作、夜班");
      await button(dialog(page), "保存").click();
      await team.getByLabel("本机标签").getByText("夜班").waitFor();
      assert.deepEqual((await calls("set_agent_tags"))[0].tags, ["工作", "夜班"]);
    },
  },
  {
    name: "隐藏工具：内置与自定义都不弹确认，重新检测也不回来，可撤销",
    async run(open) {
      const session = await start(open);
      const { page, calls } = session;
      await nav(page, "agents");
      const total = page.getByRole("heading", { name: /^\d+ 个工具$/ });
      assert.equal(await total.textContent(), "8 个工具");
      const linkPreviews = async () => (await calls("preview_link_distribution")).length;
      for (const [id, name] of [["codex:1", "Codex"], ["team-1", "团队终端"]]) {
        const card = page.locator(`[data-harness="${id}"]`);
        await button(card, `${name} 的操作`).click();
        const labels = await page.getByRole("menuitem").allTextContents();
        assert.ok(labels.includes("隐藏") && !labels.some((label) => /移除|删除/.test(label)), labels.join("、"));
        await page.getByRole("menuitem", { name: "隐藏", exact: true }).click();
        await card.waitFor({ state: "detached" });
        assert.equal(await page.locator(".sm-dialog").count(), 0, "隐藏不弹确认框");
        await toast(page, "已隐藏，文件与配置已保留");
        assert.equal(await total.textContent(), "7 个工具");
        // 内置工具的痕迹还在磁盘上：重新检测会再次识别它，但不能让它回到列表。
        const before = await linkPreviews();
        await page.getByTitle("重新检测").click();
        await page.waitForFunction((count) => window.__BACKEND__.calls.filter(([command]) => command === "preview_link_distribution").length > count, before);
        assert.equal(await card.count(), 0, `${name} 重新检测后不应回来`);
        await page.locator(".sm-toast", { hasText: "已隐藏" }).getByRole("button", { name: "撤销" }).click();
        await card.waitFor();
        assert.equal(await total.textContent(), "8 个工具");
      }
      assert.deepEqual((await calls("hide_agent")).map((args) => args.agentId), ["codex:1", "team-1"]);
      assert.deepEqual((await calls("unhide_agent")).map((args) => args.agentId), ["codex:1", "team-1"]);
      assert.equal((await calls("remove_agent")).length, 0);
    },
  },
  {
    name: "显示已隐藏：就地列出并可恢复，其他页面与添加菜单都不出现",
    async run(open) {
      const session = await start(open);
      const { page, shot } = session;
      await nav(page, "agents");
      const filter = page.getByRole("switch", { name: "显示已隐藏" });
      for (const [id, name] of [["cursor:1", "Cursor"], ["team-1", "团队终端"]]) {
        await button(page.locator(`[data-harness="${id}"]`), `${name} 的操作`).click();
        await page.getByRole("menuitem", { name: "隐藏", exact: true }).click();
        await page.locator(`[data-harness="${id}"]`).waitFor({ state: "detached" });
      }
      await button(page, "添加工具").click();
      const choices = await dialog(page).getByRole("radio").allTextContents();
      assert.ok(choices.some((text) => text.startsWith("Cherry Studio")), "没识别到的仍可添加");
      assert.ok(!choices.some((text) => /^Cursor/.test(text)), `添加菜单不列出已隐藏的：${choices}`);
      await page.keyboard.press("Escape");

      assert.equal(await filter.getAttribute("aria-checked"), "false");
      await filter.click();
      const cursor = page.locator('[data-harness="cursor:1"]');
      const team = page.locator('[data-harness="team-1"]');
      for (const card of [cursor, team]) await card.getByText("已隐藏", { exact: true }).waitFor();
      assert.equal(await cursor.locator("[data-link]").count(), 0, "隐藏的工具不能勾选分类");
      await noLayoutIssue(session, "显示已隐藏");
      await shot("11-hidden-tools-light-1280x820");
      await button(cursor, "恢复显示").click();
      await cursor.locator('[data-link="cursor=数据"]').waitFor();
      assert.equal(await cursor.getByText("已隐藏", { exact: true }).count(), 0);
      await filter.click();
      await team.waitFor({ state: "detached" });
      await cursor.waitFor();

      await nav(page, "mcp");
      await page.locator("[data-place]").first().waitFor();
      assert.equal(await page.locator('[data-place$="=custom:team-1"]').count(), 0, "MCP 页不列出已隐藏的工具");
      // 全部隐藏后说明去哪里恢复，而不是说没检测到。
      await nav(page, "agents");
      for (let left = await page.locator("[data-harness]").count(); left > 0; left -= 1) {
        const card = page.locator("[data-harness]").first();
        const id = await card.getAttribute("data-harness");
        await card.getByRole("button", { name: / 的操作$/ }).click();
        await page.getByRole("menuitem", { name: "隐藏", exact: true }).click();
        await page.locator(`[data-harness="${id}"]`).waitFor({ state: "detached" });
      }
      await page.getByText("工具都已隐藏").waitFor();
    },
  },
  {
    name: "维护 Skill：选工具后进变更中心，移除默认不勾",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "agents");
      const row = page.locator("[data-maintenance=skills-manager-import]");
      await row.getByText("可升级").waitFor();
      await button(row, "升级…").click();
      const box = dialog(page);
      await box.locator('[data-install="skills-manager-import=claudeCode"]').click();
      await box.locator('[data-install="skills-manager-import=trae"]').click();
      await button(box, "预览 3 处更改").click();
      const state = async (target) => drawer(page).locator(`[data-change="maintenance:wanted|skills-manager-import@${target}"] [role=checkbox]`).getAttribute("aria-checked");
      await drawer(page).locator('[data-change^="maintenance:wanted|"]').first().waitFor();
      assert.deepEqual([await state("claudeCode"), await state("codex"), await state("trae")], ["false", "true", "true"]);
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "已执行");
      const confirmed = (await calls("confirm_maintenance_skills")).find((args) => args.removes.length);
      assert.deepEqual([confirmed.targets, confirmed.removes, confirmed.select], [["skills-manager-import=codex", "skills-manager-import=trae"], ["skills-manager-import=claudeCode"], []]);
    },
  },
  {
    name: "同步冲突三选一并可另取名称",
    async run(open) {
      const { page, calls } = await start(open);
      await button(page.locator("[data-todo=conflict]"), "选择保留").click();
      const card = drawer(page).locator("[data-conflict=c2]");
      assert.equal(await card.getByRole("radio").count(), 3);
      assert.ok(await button(card, "用这个").isDisabled());
      await card.getByRole("radio", { name: /作为独立 Skill/ }).click();
      await card.getByLabel(/^新名字/).fill("data-clean-lab");
      await button(card, "用这个").click();
      await card.waitFor({ state: "detached" });
      const remove = drawer(page).locator("[data-conflict=c3]");
      await remove.getByRole("radio", { name: /^删除/ }).click();
      await button(remove, "移入回收站").waitFor();
      await remove.getByRole("radio", { name: /^保留/ }).click();
      await button(remove, "用这个").click();
      await remove.waitFor({ state: "detached" });
      assert.deepEqual(await calls("resolve_library_sync_conflict"), [{ id: "c2", resolution: "decide", decide: "separate:data-clean-lab" }, { id: "c3", resolution: "keep" }]);
    },
  },
  {
    name: "指纹不符：停止分发，可导入为草稿或预览后恢复原状",
    async run(open) {
      const { page, calls, shot } = await start(open);
      await nav(page, "skills");
      await page.locator("[data-skill=invoice-ocr]").click();
      await page.getByText("已停止分发").waitFor();
      assert.ok(await button(page.locator(".sm-detail [data-tool=trae]"), "安装").isDisabled());
      await button(page, "处理被改动的内容").click();
      const card = page.locator("[data-revision]");
      await card.getByRole("radio", { name: /把改动导入为草稿/ }).click();
      await button(card, "应用").click();
      await toast(page, "已导入为草稿");
      await card.getByRole("radio", { name: /恢复原状/ }).click();
      await button(card, "预览恢复…").click();
      await dialog(page).waitFor();
      await shot("11-library-edit-restore-light-1280x820");
      await page.evaluate(() => (window.__BACKEND__.state.edits = 1));
      await button(dialog(page), "备份并恢复").click();
      await dialog(page).getByText("预览编号已失效").waitFor();
      await button(dialog(page), "重新预览").click();
      await button(dialog(page), "备份并恢复").click();
      await toast(page, "已恢复成入库时的内容");
      assert.deepEqual((await calls("confirm_revision_restore")).map((args) => args.previewId), ["rr-0", "rr-1"]);

      // 工具目录里的修改：替换要先看差异。
      const install = page.locator("[data-edit]");
      await install.getByRole("radio", { name: /用资源库内容替换/ }).click();
      await button(install, "查看差异并替换…").click();
      await button(dialog(page), "备份并替换").click();
      await toast(page, "已换回资源库内容");
      const replaced = (await calls("confirm_distribution")).at(-1);
      assert.deepEqual([replaced.replaces, replaced.select], [["custom:team-1"], ["test-writer@custom:team-1"]]);
    },
  },
  {
    name: "版本：推荐版本不能删，删除进回收站并可恢复",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "skills");
      await page.locator("[data-skill=slide-maker]").click();
      await page.getByRole("tab", { name: "变体与版本" }).click();
      await button(page, "v2.2.0 的操作").click();
      assert.ok(await page.getByRole("menuitem", { name: "删除版本…" }).isDisabled());
      await page.keyboard.press("Escape");
      await button(page, "v2.1.0 的操作").click();
      await page.getByRole("menuitem", { name: "删除版本…" }).click();
      await dialog(page).getByText("30 天内可以恢复").waitFor();
      await button(dialog(page), "移入回收站").click();
      await toast(page, "v2.1.0 已移入回收站");
      assert.deepEqual(await calls("delete_library_item"), [{ skill: "slide-maker", variant: "general", version: "2.1.0" }]);
      await closeDetail(page);
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /回收站与历史/ }).click();
      await button(page.locator('[data-trash="t-slide-maker-2.1.0"]'), "恢复").click();
      await page.getByText("要在变更中心确认后才会改动").waitFor();
      await button(page, "清理到期内容…").click();
      await dialog(page).getByText("之后无法恢复").waitFor();
      await button(dialog(page), "取消").click();
      assert.equal((await calls("confirm_library_purge")).length, 0);
    },
  },
  {
    name: "导入：同名必须先选处理方式",
    async run(open) {
      const { page, calls } = await start(open);
      await nav(page, "skills");
      await button(page, "导入").click();
      await button(page, "浏览…").click();
      const same = page.locator("[data-import=pdf-tools]");
      assert.equal(await same.getAttribute("aria-checked"), "false", "同名的不替本人勾选");
      await same.click();
      assert.ok(await button(page, "导入所选 2 项").isDisabled());
      await button(page, "查看差异").click();
      await page.getByText("+ references/ocr.md").waitFor();
      await page.getByRole("radio", { name: /作为独立 Skill/ }).click();
      await page.getByLabel(/^新名字/).fill("pdf-tools-lab");
      await button(page, "导入所选 2 项").click();
      await toast(page, "已导入 csv-diff、pdf-tools-lab");
      assert.deepEqual((await calls("import_library_skills"))[0].decisions, [{ path: "pdf-tools", choice: "separate", name: "pdf-tools-lab" }]);
    },
  },
  {
    name: "验证与文件：正文按 Markdown 显示，不执行 HTML",
    async run(open) {
      const { page, shot } = await start(open);
      await nav(page, "skills");
      await page.locator("[data-skill=pdf-tools]").click();
      await page.getByRole("tab", { name: "验证与文件" }).click();
      await page.getByRole("heading", { name: "什么时候用" }).waitFor();
      assert.equal(await page.evaluate(() => window.__pwned), undefined);
      assert.equal(await page.locator(".sm-doc a, .sm-doc script").count(), 0);
      await page.getByLabel("验证目标").selectOption("cursor");
      await button(page, "发起验证").click();
      await dialog(page).getByText("确认列表里有这个 Skill").waitFor();
      await button(dialog(page), "通过").click();
      await dialog(page).waitFor({ state: "detached" });
      await shot("12-verify-files-light-1280x820");
    },
  },
  {
    name: "搜索面板：键盘可用，按名称和简介找，不放高危操作",
    async run(open) {
      const { page } = await start(open);
      await page.keyboard.press("Control+k");
      const input = page.getByRole("combobox", { name: "搜索" });
      const all = await page.locator("#sm-found").innerText();
      assert.ok(!/批准|删除|移除|执行/.test(all.replace("待批准、变更、冲突", "")), all);
      await input.fill("可搜索的文字层");
      await page.keyboard.press("Enter");
      await page.locator(".sm-detail").getByRole("heading", { name: "pdf-tools" }).waitFor();
      await page.keyboard.press("Control+k");
      await input.fill("团队终端");
      await page.keyboard.press("Enter");
      await page.locator('[data-harness="team-1"].sm-flash').waitFor();
      await page.keyboard.press("Control+k");
      await page.keyboard.press("Escape");
      await page.locator(".sm-palette").waitFor({ state: "detached" });
    },
  },
  {
    name: "外观：默认浅色，旧设置沿用，重新打开仍保留",
    async run(open) {
      const { page } = await start(open, { scheme: "dark" });
      const theme = () => page.locator(".sm-app").evaluate((element) => ({ ...element.dataset }));
      assert.deepEqual(await theme(), { hue: "indigo", theme: "light", background: "solid", rail: "expanded" }, "没选过时不跟随系统变暗");
      await nav(page, "settings");
      await page.locator("[data-mode=system]").click();
      assert.equal((await theme()).theme, "dark");
      await page.locator("[data-hue-choice=pine]").click();
      await page.reload();
      await page.locator("[data-hue=pine][data-theme=dark]").waitFor();
      assert.deepEqual(await page.evaluate(() => [localStorage.getItem("skills-manager.theme"), localStorage.getItem("skills-manager.palette")]), ["system", "pine"]);
      const old = await open({ storage: { "skills-manager.theme": "dark", "skills-manager.palette": "m3-berry" } });
      await old.page.locator("[data-hue=indigo][data-theme=dark]").waitFor();
    },
  },
  {
    name: "设置：密钥不回显，敏感内容由本人决定，更新与回退都要确认",
    async run(open) {
      const { page, calls } = await start(open);
      await button(page.locator("[data-todo=secret]"), "决定").click();
      const sync = page.locator("[data-setting=sync]");
      await sync.getByText("log-triage v1.0.3 有内容像密钥或本机信息").waitFor();
      await button(sync, "不同步这个版本").click();
      await toast(page, "不再参与同步");
      await button(sync, "修改连接").click();
      assert.equal(await sync.getByLabel("Secret Access Key").inputValue(), "");
      await sync.getByLabel("Bucket").fill("new-bucket");
      await button(sync, "保存").click();
      await toast(page, "同步设置已保存");
      const [saved] = await calls("save_library_sync_config");
      assert.deepEqual([saved.input.bucket, saved.input.secretAccessKey], ["new-bucket", ""]);
      await button(page.locator("[data-setting=about]"), "检查更新").click();
      await button(page.locator("[data-setting=about]"), "下载并安装").click();
      await dialog(page).getByText("SHA-256 校验通过后替换当前程序").waitFor();
      await button(dialog(page), "取消").click();
      assert.equal((await calls("install_app_update")).length, 0);
      await button(page.locator("[data-setting=legacy]"), "回退…").click();
      await dialog(page).getByText("建议取消后先卸载").waitFor();
      await button(dialog(page), "取消").click();
      assert.equal((await calls("request_migration_rollback")).length, 0);
      await page.locator("[data-join=codex]").click();
      await dialog(page).getByText("D:\\Apps\\SkillsManager.exe mcp").waitFor();
      await button(dialog(page), "确认写入").click();
      await toast(page, "已接入 Codex");
      assert.deepEqual((await calls("confirm_self_registration"))[0].targets, ["codex"]);
    },
  },
  {
    name: "AI 待审、草稿入库与分类管理",
    async run(open) {
      const { page, calls } = await start(open);
      await button(page.locator("[data-todo=review]"), "审核").click();
      await button(page.locator("[data-review=prompt-kit]"), "批准").click();
      await toast(page, "已放进「提示工程」并锁定");
      await closeDetail(page);
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /^草稿/ }).click();
      await page.locator("[data-draft=dr-ui-review-1] > button").click();
      assert.ok(await button(page, "入库").isDisabled(), "没通过验证不能入库");
      await page.locator("[data-draft=dr-git-flow-1] > button").click();
      await button(page, "入库").click();
      await toast(page, "git-flow v2.1.0 已入库");
      await closeDetail(page);
      await button(page.locator(".sm-sub"), "文档 5").click();
      await button(page, "管理分类").click();
      await button(dialog(page), "重命名 文档").click();
      await dialog(page).getByLabel("文档 的新名字").fill("资料");
      await button(dialog(page), "保存").click();
      await page.locator('.sm-sub [aria-pressed="true"]', { hasText: "资料" }).waitFor({ state: "attached" });
      await button(dialog(page), "删除 运维…").click();
      await dialog(page).getByText("Claude Code、Codex、团队终端 不再按它安装").waitFor();
      await button(dialog(page), "删除「运维」").click();
      await dialog(page).locator("[data-category=运维]").waitFor({ state: "detached" });
      assert.deepEqual((await calls("delete_library_category")).map((args) => args.confirmed), [false, true]);
    },
  },
  {
    name: "改分类：读取再慢也立即提示并关闭，后台只重读和分类有关的几项",
    async run(open) {
      const { page } = await start(open, { synthetic: { interval: 0 } });
      await openTagging(page, "prompt-kit");
      await dialog(page).getByRole("checkbox", { name: "开发" }).click();
      await slowDown(page, [...CATEGORY_READS, ...HEAVY], 2000);
      let took;
      const commands = await during(page, async () => {
        took = await closingTime(page, () => button(dialog(page), "保存并锁定").click());
        await toast(page, "prompt-kit 已放进「开发」并锁定");
        assert.ok(await reading(page, "list_library_skills"), "提示出现时后台还在读");
      });
      assert.ok(took <= 200, `${Math.round(took)} 毫秒后才关闭`);
      assert.deepEqual(commands.filter((command) => HEAVY.includes(command)), [], "安装、同步状态、本机修改和登记预览都和分类无关");
      assert.ok(commands.length <= 7, `一共 ${commands.length} 次：${commands.join("、")}`);
      assert.equal(commands.filter((command) => command === "preview_link_distribution").length, 1, "按分类安装的那份预览要重算");
      await page.locator(".sm-skill-head").getByText("开发 · 分类已锁定").waitFor();
      await nav(page, "workbench");
      await page.locator(".sm-pick", { hasText: "安装 prompt-kit" }).first().waitFor();
    },
  },
  {
    name: "改分类时停在详情的哪一页都不超过 7 次调用；历史页在版本有变化时才重读",
    async run(open) {
      const { page } = await start(open, { synthetic: { interval: 0 } });
      const show = async (skill, tab) => {
        await nav(page, "skills");
        await page.locator(`[data-skill=${skill}]`).click();
        await page.getByRole("tab", { name: tab }).click();
      };
      for (const [tab, category] of [["概览与分发", "开发"], ["变体与版本", "文档"], ["验证与文件", "数据"], ["历史", "设计"]]) {
        await show("prompt-kit", tab);
        await openTagging(page, "prompt-kit");
        await dialog(page).getByRole("checkbox", { name: category }).click();
        const commands = await during(page, () => button(dialog(page), "保存并锁定").click());
        assert.ok(commands.length <= 7, `停在「${tab}」时 ${commands.length} 次：${commands.join("、")}`);
      }
      await show("pdf-tools", "历史");
      const older = page.locator(".sm-detail .sm-targets li", { hasText: "v2.2.1 入库" });
      await older.waitFor();
      assert.equal(await older.getByText("推荐", { exact: true }).count(), 0);
      // 别的进程改了推荐版本：切回窗口后历史页要跟着变。
      await page.evaluate(() => {
        const { revision, version } = window.__BACKEND__.installs.find((item) => item.skill === "pdf-tools" && item.version === "2.2.1");
        return window.__TAURI_INTERNALS__.invoke("set_library_recommended", { name: "pdf-tools", variant: "general", version, revision });
      });
      await aMinuteLater(page);
      await focusWindow(page);
      await older.getByText("推荐", { exact: true }).waitFor();
    },
  },
  {
    name: "改分类的其他入口：写好就提示，先按改好的显示，都不触发整页刷新",
    async run(open) {
      const { page, calls } = await start(open, { synthetic: { interval: 0 } });
      await slowDown(page, CATEGORY_READS, 800);
      const light = async (what, act) => {
        const commands = await during(page, act);
        assert.deepEqual(commands.filter((command) => HEAVY.includes(command)), [], what);
        assert.ok(commands.length <= 7, `${what}：${commands.join("、")}`);
        assert.equal(commands.filter((command) => command === "preview_link_distribution").length, 1, what);
      };
      const early = async (what) => assert.ok(await reading(page, "list_library_categories"), `${what}：不等重新读完`);

      await nav(page, "skills");
      await page.locator("[data-skill=pdf-tools]").click();
      await button(page.locator(".sm-skill-head"), "更多操作").click();
      await idle(page);
      await light("解除分类锁定", async () => {
        await page.getByRole("menuitem", { name: "解除分类锁定" }).click();
        await toast(page, "pdf-tools 的分类已解除锁定");
        await early("解除分类锁定");
      });

      await openTagging(page, "pdf-tools");
      await light("改分类里新建分类", async () => {
        await dialog(page).getByLabel("新建分类").fill("测试");
        await button(dialog(page), "添加").click();
        await toast(page, "已新建「测试」");
        assert.equal(await dialog(page).getByRole("checkbox", { name: "测试" }).getAttribute("aria-checked"), "true");
        await early("改分类里新建分类");
      });
      await button(dialog(page), "取消").click();

      await closeDetail(page);
      await button(page, "管理分类").click();
      await light("新建分类", async () => {
        await dialog(page).getByLabel("新分类").fill("归档");
        await button(dialog(page), "添加").click();
        await dialog(page).locator("[data-category=归档]").waitFor();
        await toast(page, "已新建「归档」");
        await early("新建分类");
      });
      await light("重命名", async () => {
        await button(dialog(page), "重命名 文档").click();
        await dialog(page).getByLabel("文档 的新名字").fill("资料");
        await button(dialog(page), "保存").click();
        await dialog(page).locator("[data-category=资料]").waitFor();
        assert.equal(await dialog(page).locator("[data-category=文档]").count(), 0);
        await toast(page, "「文档」已改名为「资料」");
        await early("重命名");
      });
      assert.deepEqual(await during(page, async () => {
        await button(dialog(page), "删除 运维…").click();
        await dialog(page).getByText("不再按它安装").waitFor();
      }), ["delete_library_category"], "只问影响，不刷新");
      await light("删除分类", async () => {
        await button(dialog(page), "删除「运维」").click();
        await dialog(page).locator("[data-category=运维]").waitFor({ state: "detached" });
        await toast(page, "已删除「运维」");
        await early("删除分类");
      });
      await button(dialog(page), "完成").click();
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /^AI 分类待审/ }).click();
      await light("批准建议", async () => {
        await button(page.locator("[data-review=prompt-kit]"), "批准").click();
        await page.locator("[data-review=prompt-kit]").waitFor({ state: "detached" });
        await toast(page, "已放进「提示工程」并锁定");
        await early("批准建议");
      });
      await light("单个重新分类", async () => {
        await button(page.locator("[data-review=web-clipper]"), "重新分类").click();
        await toast(page, "web-clipper 已重新分类");
        await early("单个重新分类");
      });
      await closeDetail(page);
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: "多选" }).click();
      await page.locator("[data-skill=api-mock]").click();
      await idle(page);
      await light("批量重新分类", async () => {
        await button(page, "AI 重新分类").click();
        await toast(page, "1 个 Skill 已重新分类");
        await page.locator(".sm-batch").waitFor({ state: "detached" });
        await early("批量重新分类");
      });

      await nav(page, "agents");
      const chip = page.locator('[data-link="cursor=数据"]');
      for (const [on, text] of [["true", "Cursor 会安装「数据」"], ["false", "Cursor 不再按「数据」安装"]]) {
        await light(text, async () => {
          await chip.click();
          await page.locator(`[data-link="cursor=数据"][aria-checked=${on}]`).waitFor();
          await toast(page, text);
          await early(text);
        });
        assert.equal(await chip.getAttribute("aria-checked"), on, "重新读到之后还是一样");
      }
      assert.equal((await calls("list_library_installs")).length, 1, "整个过程只有打开时整页读过一次");
    },
  },
  {
    name: "整页刷新还没完就改分类：照样立即关闭，改之前读的旧内容不会盖回来",
    async run(open) {
      const { page, calls } = await start(open, { synthetic: { interval: 0 } });
      await openTagging(page, "prompt-kit");
      await dialog(page).getByRole("checkbox", { name: "开发" }).click();
      await slowDown(page, [...CATEGORY_READS, ...HEAVY], 700);
      await aMinuteLater(page);
      await focusWindow(page);
      await page.waitForFunction(() => window.__BACKEND__.running.list_library_skills > 0);
      const took = await closingTime(page, () => button(dialog(page), "保存并锁定").click());
      assert.ok(took <= 200, `${Math.round(took)} 毫秒后才关闭`);
      await idle(page);
      await page.locator(".sm-skill-head").getByText("开发 · 分类已锁定").waitFor();
      assert.equal((await calls("list_library_installs")).length, 3, "打开、切回窗口各一次；保存时整页刷新没完，再整页读一次");
      await closeDetail(page);
      await page.locator("[data-skill=pdf-tools]").click();
      await button(page, "更新 2 处").waitFor();
      await nav(page, "workbench");
      await page.locator(".sm-pick", { hasText: "安装 prompt-kit" }).first().waitFor();
    },
  },
  {
    name: "后台还在比对时又拨了开关：分类带来的变更和刚拨的都在",
    async run(open) {
      const { page } = await start(open, { synthetic: { interval: 0 } });
      await openTagging(page, "prompt-kit");
      await dialog(page).getByRole("checkbox", { name: "开发" }).click();
      await slowDown(page, ["preview_link_distribution"], 700);
      await button(dialog(page), "保存并锁定").click();
      await page.waitForFunction(() => window.__BACKEND__.running.preview_link_distribution > 0);
      const claude = page.locator(".sm-detail [data-tool=claude]");
      await button(claude, "安装").click();
      await idle(page);
      await claude.getByText("待确认安装").waitFor();
      await nav(page, "workbench");
      await page.locator("[data-target=cursor] .sm-pick", { hasText: "安装 prompt-kit" }).waitFor();
      await page.locator("[data-target=claude] .sm-pick", { hasText: "安装 prompt-kit" }).waitFor();
    },
  },
  {
    name: "改分类后读不回来：保存照样算数，并说明界面没能刷新",
    async run(open) {
      const { page } = await start(open, { synthetic: { interval: 0 } });
      await openTagging(page, "prompt-kit");
      await dialog(page).getByRole("checkbox", { name: "开发" }).click();
      await page.evaluate(() => { window.__BACKEND__.broken.list_library_categories = "资源库索引不可读：磁盘正忙"; });
      await button(dialog(page), "保存并锁定").click();
      await toast(page, "prompt-kit 已放进「开发」并锁定");
      await toast(page, "已保存，但界面没能刷新：资源库索引不可读：磁盘正忙");
      await page.locator(".sm-skill-head").getByText("开发 · 分类已锁定").waitFor();
    },
  },
  {
    name: "轮询：上一轮没回来就跳过，回来后接着读",
    async run(open) {
      const { page, calls } = await start(open, { synthetic: { interval: 60 } });
      await page.evaluate(() => {
        window.__BACKEND__.slow.get_library_sync_status = 500;
        window.__BACKEND__.peak.get_library_sync_status = 0;
      });
      const before = (await calls("get_library_sync_status")).length;
      await page.waitForTimeout(1700);
      assert.equal(await page.evaluate(() => window.__BACKEND__.peak.get_library_sync_status), 1, "同时只能有一轮在读");
      assert.ok((await calls("get_library_sync_status")).length - before >= 2, "前一轮回来后要接着轮询");
    },
  },
  {
    name: "切回窗口：刚刷新过或正在刷新就不重复读，隔久了或上次没读到才读",
    async run(open) {
      const { page } = await start(open, { synthetic: { interval: 0 } });
      await idle(page);
      const back = async (times) => { for (let time = 0; time < times; time++) await focusWindow(page); };
      const full = (commands) => commands.filter((command) => command === "list_library_installs").length;
      assert.deepEqual(await during(page, () => back(3)), [], "刚读过");
      await aMinuteLater(page);
      await slowDown(page, ["list_library_installs"], 300);
      assert.equal(full(await during(page, () => back(3))), 1, "正在刷新时不叠加");
      await aMinuteLater(page);
      await page.evaluate(() => { window.__BACKEND__.broken.list_library_installs = "技能目录暂时读不到"; });
      assert.equal(full(await during(page, () => back(1))), 1);
      await page.evaluate(() => { delete window.__BACKEND__.broken.list_library_installs; });
      assert.equal(full(await during(page, () => back(1))), 1, "上次没读到的，切回来就再读");
    },
  },
  {
    name: "文件清单和只读核对：打开「验证与文件」才读，之后刷新不重读",
    async run(open) {
      const { page, calls } = await start(open, { synthetic: { interval: 0 } });
      const lists = async () => (await calls("get_library_revision_files")).length;
      await nav(page, "skills");
      await page.locator("[data-skill=pdf-tools]").click();
      for (const tab of ["变体与版本", "历史", "概览与分发"]) await page.getByRole("tab", { name: tab }).click();
      await idle(page);
      assert.equal(await lists(), 0, "没打开就不读");
      await page.getByRole("tab", { name: "验证与文件" }).click();
      await page.getByText("3 个 · 只读").waitFor();
      await page.getByRole("heading", { name: "什么时候用" }).waitFor();
      assert.equal(await lists(), 1);
      await button(page.locator(".sm-skill-head"), "更多操作").click();
      await page.getByRole("menuitem", { name: "解除分类锁定" }).click();
      await idle(page);
      assert.equal(await lists(), 1, "刷新详情时不再列一遍文件");
      await page.getByLabel("查看哪个版本").selectOption({ label: "general · v2.1.0" });
      await page.getByText("未完全只读").waitFor();
      assert.equal(await lists(), 2);
      const [first, second] = await calls("get_library_revision_files");
      assert.notEqual(first.revision, second.revision);
    },
  },
  {
    name: "带大依赖目录的 Skill：说明有多少依赖文件，不替本人勾选，勾了就整份带入",
    async run(open) {
      const { page, calls, shot } = await start(open, { synthetic: { machine: true, interval: 0 } });
      await nav(page, "skills");
      await button(page, "导入").click();
      await button(page, "浏览…").click();
      const kit = page.locator("[data-import=motion-kit]");
      await kit.getByText("含 5,313 个依赖文件（scripts/node_modules）").waitFor();
      assert.equal(await kit.getAttribute("aria-checked"), "false", "要不要带入由本人决定");
      assert.equal(await page.locator("[data-import=csv-diff]").getAttribute("aria-checked"), "true");
      assert.equal(await page.locator("[data-import=csv-diff]").getByText("依赖文件").count(), 0);
      await shot("13-import-dependencies-light-1280x820");
      await kit.click();
      await button(page, "导入所选 2 项").click();
      await toast(page, "已导入 csv-diff、motion-kit");
      assert.deepEqual((await calls("import_library_skills"))[0], { source: "C:\\Users\\demo\\Documents\\skills", paths: ["csv-diff", "motion-kit"], decisions: [] });
      await closeDetail(page);
      await button(page.locator(".sm-listbar"), "更多").click();
      await page.getByRole("menuitem", { name: /^接管已有 Skill/ }).click();
      await page.locator("[data-adopt=h5]").getByText("含 1,204 个依赖文件（node_modules）").waitFor();
      assert.equal(await page.locator("[data-adopt=h1]").getByText("依赖文件").count(), 0);
    },
  },
  {
    name: "窗口：标题栏拖动、双击最大化与三个按钮",
    async run(open) {
      const { page } = await start(open);
      await page.locator(".sm-bar").click({ position: { x: 300, y: 20 } });
      await page.waitForFunction(() => window.__BACKEND__.state.dragged);
      await page.locator(".sm-bar").dblclick({ position: { x: 300, y: 20 } });
      await page.waitForFunction(() => window.__BACKEND__.state.maximized);
      await button(page.locator(".sm-win"), "最小化").click();
      await button(page.locator(".sm-win"), "关闭").click();
      const calls = await page.evaluate(() => window.__BACKEND__.calls.map(([name]) => name));
      for (const name of ["minimize", "close", "toggle_maximize"]) assert.ok(calls.includes(`plugin:window|${name}`), name);
    },
  },
  {
    name: "空资源库给出下一步",
    async run(open) {
      const { page } = await start(open, { synthetic: { empty: true } });
      await page.getByRole("heading", { name: "从导入第一个 Skill 开始" }).waitFor();
      await page.getByText("资源库还是空的").waitFor();
      await button(page, "导入第一个 Skill").click();
      await page.locator("[data-task=import]").waitFor();
    },
  },
  {
    name: "不展开环境变量的工具：默认不勾选，勾选后再确认一次才写入",
    async run(open) {
      const session = await start(open, { synthetic: { antigravity: true, plaintext: ["antigravity"] } });
      const { page, calls, shot } = session;
      const WARNING = "将明文写入密钥到配置文件：Antigravity 不会展开 headers.Authorization 里的环境变量引用，勾选后会写入 GITHUB_TOKEN 的真实值";
      await nav(page, "mcp");
      await page.locator('[data-place="github=antigravity"]').click();
      await page.locator('[data-place="github=custom:team-1"]').click();
      await page.getByText("改了 2 处写入目标").waitFor();
      await button(page, "预览更改").click();
      const row = drawer(page).locator('[data-change="mcp:wanted|github@antigravity"]');
      await row.getByText(WARNING).waitFor();
      assert.equal(await row.getByText(/也会读到/).count(), 0, "没有附带说明");
      assert.equal(await row.locator("[role=checkbox]").getAttribute("aria-checked"), "false", "明文写入的行默认不勾选");
      assert.ok(!(await page.content()).includes("synthetic-secret"), "页面里没有任何密钥值");
      assert.ok(!(await page.content()).includes("GITHUB_TOKEN 的值"), "页面里没有任何密钥值");
      await row.scrollIntoViewIfNeeded();
      await page.waitForTimeout(400);
      await noLayoutIssue(session, "明文警告行");
      await shot("20-plaintext-row-light-1280x820");

      // 没勾选就执行：其余项照常执行，这一项不进 select，写入意图还在（没有写进去）。
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "已执行");
      const skipped = (await calls("confirm_mcp_distribution")).find((args) => args.targets.includes("github=antigravity"));
      assert.ok(skipped, "其余项照常执行，调用确实发生过");
      assert.ok(!skipped.select.includes("github@antigravity"), "没勾选的明文项不进 select");
      await page.getByText("改了 1 处写入目标").waitFor();

      // 移除与明文写入同一批：确认框两块都列，一起执行。
      await page.keyboard.press("Escape");
      await page.locator('[data-place="github=codex"]').click();
      await page.getByText("改了 2 处写入目标").waitFor();
      await button(page, "预览更改").click();
      const rowAgain = drawer(page).locator('[data-change="mcp:wanted|github@antigravity"]');
      await rowAgain.locator("[role=checkbox]").click();
      await drawer(page).locator('[data-change="mcp:wanted|github@codex"] [role=checkbox]').click();
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      const box = dialog(page);
      await box.getByText("这 1 项会把密钥明文写进配置文件：").waitFor();
      await box.getByText("github → Antigravity").waitFor();
      await box.getByText(/从 Codex 移除/).waitFor();
      await shot("21-plaintext-confirm-light-1280x820");
      await button(box, "取消").click();
      assert.equal((await calls("confirm_mcp_distribution")).filter((args) => args.removes.includes("github=codex") && args.select.includes("github@antigravity")).length, 0, "取消不写入");
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await button(dialog(page), /^移除并执行 \d+ 项，含 1 项明文写入/).click();
      await toast(page, "已执行");
      const confirmed = (await calls("confirm_mcp_distribution")).at(-1);
      assert.ok(confirmed.removes.includes("github=codex"), "移除在同一批里执行");
      assert.ok(confirmed.select.includes("github@antigravity"), "勾选过的明文项进 select");
      assert.ok(confirmed.select.includes("github@codex"), "勾选过的移除项进 select");

      // 暗色与窄屏下的同一个状态；暗色补一张警告行。
      for (const [label, options] of [["dark-1280x820", { storage: { "skills-manager.theme": "dark" } }], ["light-960x680", { width: 960, height: 680, storage: { "skills-manager.theme": "light" } }]]) {
        const again = await start(open, { synthetic: { antigravity: true, plaintext: ["antigravity"] }, ...options });
        await nav(again.page, "mcp");
        await again.page.locator('[data-place="github=antigravity"]').click();
        await button(again.page, "预览更改").click();
        const rowDark = drawer(again.page).locator('[data-change="mcp:wanted|github@antigravity"]');
        await rowDark.getByText(WARNING).waitFor();
        await rowDark.scrollIntoViewIfNeeded();
        await again.page.waitForTimeout(300);
        if (label === "dark-1280x820") await again.shot("20-plaintext-row-dark-1280x820");
        await rowDark.locator("[role=checkbox]").click();
        await drawer(again.page).getByRole("button", { name: /^执行所选/ }).click();
        await dialog(again.page).getByText("这 1 项会把密钥明文写进配置文件：").waitFor();
        assert.deepEqual(await again.layout(), [], `明文确认框 ${label}`);
        await again.shot(`23-plaintext-confirm-${label}`);
        await again.close();
      }
    },
  },
  {
    name: "Qoder 的 IDE 和命令行版是两个写入目标",
    async run(open) {
      const session = await start(open, { synthetic: { qoder: true, dsh: true } });
      const { page, calls, shot } = session;
      await nav(page, "mcp");
      await page.getByText("DSH 的 MCP 只能导入，不能写入。").waitFor();
      assert.equal(await page.locator('[data-place="filesystem=dsh"]').count(), 0, "只读的工具不出现在写入目标里");
      const card = page.locator("[data-mcp=filesystem]");
      const ide = card.locator('[data-place="filesystem=qoder.ide"]');
      const cli = card.locator('[data-place="filesystem=qoder.cli"]');
      assert.equal(await ide.textContent(), "Qoder IDE");
      assert.equal(await cli.textContent(), "Qoder CLI");
      await ide.click();
      await cli.click();
      await page.getByText("改了 2 处写入目标").waitFor();
      await button(page, "预览更改").click();
      await drawer(page).locator('[data-change="mcp:wanted|filesystem@qoder.ide"]').waitFor();
      await drawer(page).locator('[data-change="mcp:wanted|filesystem@qoder.cli"]').waitFor();
      const previews = await calls("preview_mcp_distribution");
      const preview = previews.find((args) => args.targets.length === 2 && args.targets.includes("filesystem=qoder.ide"));
      assert.deepEqual(preview.targets, ["filesystem=qoder.ide", "filesystem=qoder.cli"]);
      // 同一份工具的两份配置互不影响：取消勾选 IDE，CLI 还在。
      await drawer(page).locator('[data-change="mcp:wanted|filesystem@qoder.ide"] [role=checkbox]').click();
      await drawer(page).getByRole("button", { name: /^执行所选/ }).click();
      await toast(page, "已执行");
      const confirmed = (await calls("confirm_mcp_distribution")).find((args) => args.targets.includes("filesystem=qoder.cli"));
      assert.deepEqual(confirmed.targets, ["filesystem=qoder.ide", "filesystem=qoder.cli"]);
      // IDE 那行没勾选就没有写入，意图还在；先放弃掉，再验带请求头的服务。
      await page.keyboard.press("Escape");
      await button(page, "放弃").click();
      await page.locator(".sm-dock").waitFor({ state: "detached" });

      // 带请求头的服务：Qoder IDE 先说清为什么不写，而不是写坏。
      await page.locator("[data-mcp=github]").locator('[data-place="github=qoder.ide"]').click();
      await page.getByText("改了 1 处写入目标").waitFor();
      await button(page, "预览更改").click();
      await drawer(page).getByText("Qoder IDE 的文档没有说明请求头写法，带请求头的服务先不写入").waitFor();
      await shot("26-qoder-blocked-light-1280x820");
      await page.keyboard.press("Escape");
      await button(page, "放弃").click();
      await page.locator(".sm-dock").waitFor({ state: "detached" });

      // 导入框：停用的来源与不会带过来的字段都写明。
      await button(page, "从工具导入").click();
      const candidate = dialog(page).locator("[data-candidate=postgres-2]");
      await candidate.getByText("在 Trae 里是停用的，导入后按启用处理").waitFor();
      await candidate.getByText("不会带过来：cwd、timeout").waitFor();
      await noLayoutIssue(session, "导入候选");
      await shot("22-import-disabled-light-1280x820");
      await page.keyboard.press("Escape");

      // 同一个服务写进 IDE 和 CLI 也是一个：卡上计一个，详情里只列一次。
      await nav(page, "agents");
      const qoder = page.locator('[data-harness="qoder:1"]');
      await qoder.getByText("1 个 MCP").waitFor();
      await button(qoder, "Qoder 的操作").click();
      await page.getByRole("menuitem", { name: "查看装了什么" }).click();
      await dialog(page).getByText(/IDE：/).waitFor();
      await dialog(page).getByText(/CLI：/).waitFor();
      await dialog(page).getByText("由资源库写入的 MCP：filesystem", { exact: true }).waitFor();
      await noLayoutIssue(session, "Qoder 详情");
      await shot("24-qoder-detail-light-1280x820");

      // 一张卡上两个写入目标的样子：暗色与窄屏各看一遍。
      for (const [label, options] of [["dark-1280x820", { storage: { "skills-manager.theme": "dark" } }], ["light-960x680", { width: 960, height: 680, storage: { "skills-manager.theme": "light" } }]]) {
        const again = await start(open, { synthetic: { qoder: true, dsh: true }, ...options });
        await nav(again.page, "mcp");
        await again.page.locator('[data-place="filesystem=qoder.cli"]').waitFor();
        assert.deepEqual(await again.layout(), [], `Qoder 两个目标 ${label}`);
        await again.shot(`25-qoder-places-${label}`);
        await again.close();
      }
    },
  },

];

