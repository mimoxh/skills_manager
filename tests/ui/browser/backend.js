/**
 * 合成后端：在页面里代替 Tauri IPC，数据全部是编的，只存在内存里。
 *
 * 只模拟界面要依赖的契约：预览带编号、内容变了编号就失效、确认只执行勾选项、
 * 同目录多来源必须选一个、密钥从不出现在返回值里。真实规则由 src-tauri/tests 覆盖。
 */
(() => {
  const U = "C:\\Users\\demo\\";
  const options = window.__SYNTHETIC__ ?? {};
  const ago = (minutes) => new Date(Date.now() - minutes * 60_000).toISOString();
  const later = (days) => new Date(Date.now() + days * 86_400_000).toISOString();
  const hash = (text) => {
    let out = "";
    for (let round = 0; out.length < 64; round++) {
      let value = 2166136261 ^ round;
      for (const char of text) value = Math.imul(value ^ char.codePointAt(0), 16777619);
      out += (value >>> 0).toString(16).padStart(8, "0");
    }
    return out.slice(0, 64);
  };
  const rev = (text) => `sha256:${hash(text)}`;
  const calls = [];
  // `interval`：改掉轮询间隔（毫秒），0 表示不轮询。
  if (options.interval !== undefined) {
    const every = window.setInterval.bind(window);
    window.setInterval = (run) => (options.interval ? every(run, options.interval) : 0);
  }
  const clone = (value) => (value === undefined ? value : JSON.parse(JSON.stringify(value)));

  // —— 工具 ——
  const agent = (id, type, name, path, extra = {}) => ({ id, name, type, skillsPath: path, adapterConfig: null, userTags: [], supportsUniversal: true, ...extra });
  const agents = [
    agent("claudeCode:1", "claudeCode", "Claude Code", `${U}.claude\\skills`),
    agent("codex:1", "codex", "Codex", `${U}.codex\\skills`),
    agent("trae:1", "trae", "Trae", `${U}.trae\\skills`),
    agent("team-1", "custom", "团队终端", "D:\\team-agent\\skills", { adapterConfig: { mcpFormat: "generic", mcpConfigPath: "D:\\team-agent\\mcp.json" }, userTags: ["工作", "试用"] }),
    agent("cursor:1", "cursor", "Cursor", `${U}.cursor\\skills`, { adapterConfig: { mcpConfigPath: `${U}.cursor\\mcp.json` } }),
    agent("claude:1", "claude", "Claude", `${U}AppData\\Roaming\\Claude\\skills`),
    agent("claudeCowork:1", "claudeCowork", "Claude Desktop Cowork", `${U}AppData\\Local\\Claude-3p\\local-agent-mode-sessions\\skills-plugin\\ws-1\\plugin-1\\skills`),
    agent("opencode:1", "opencode", "OpenCode", `${U}.config\\opencode\\skills`),
  ];
  // `machine`：一台装满各种工具的机器。Codex 与 Cursor 共用 ~/.agents/skills，OpenCode 已隐藏但同样会读。
  const machine = Boolean(options.machine);
  const COMMONS = { id: "shared:1", type: "shared", name: "共享目录", skillsPath: `${U}.agents\\skills` };
  const SHARING = machine ? ["codex", "cursor", "opencode"] : [];
  const ENGINE = `${U}AppData\\Roaming\\Xiaomi MiMo\\engine-config\\skills`;
  if (machine) {
    agents.push(
      agent("devin:1", "devin", "Devin CLI", `${U}AppData\\Roaming\\devin\\skills`),
      agent("xiaomiMimo:1", "xiaomiMimo", "小米 MiMo 桌面版", ENGINE),
      agent("orcaBots:bot", "orcaBots", "Orca Bot: bot", `${U}.orca\\bots\\bot\\skills`),
      agent("orcaBots:release-notes", "orcaBots", "Orca Bot: release-notes", `${U}.orca\\bots\\release-notes\\skills`),
    );
  }
  if (options.qoder) agents.push(agent("qoder:1", "qoder", "Qoder", `${U}.qoder\\skills`));
  if (options.antigravity) agents.push(agent("antigravity:1", "antigravity", "Antigravity", `${U}.gemini\\skills`));
  if (options.dsh) agents.push(agent("dsh:1", "dsh", "DSH", `${U}.dsh\\skills`));
  /** 内置工具的安装痕迹：一直在磁盘上，每次读取列表都会重新识别，从列表里拿掉也会回来。 */
  const traces = clone(agents.filter((item) => item.type !== "custom"));
  const hiddenIds = [];
  const listAgents = (includeHidden = false) => {
    for (const trace of traces) if (!agents.some((item) => item.id === trace.id)) agents.push(clone(trace));
    return agents.filter((item) => includeHidden || !hiddenIds.includes(item.id));
  };
  const isShown = (target) => listAgents().some((item) => targetOf(item) === target || targetOf(item) === target.split(".")[0]);
  const targetOf = (item) => (item.type === "custom" ? `custom:${item.id}` : item.type);
  const byTarget = (target) => {
    if (target === "shared") return COMMONS;
    const tool = target.startsWith("custom:") ? target : target.split(".")[0];
    return agents.find((item) => targetOf(item) === tool || targetOf(item) === target);
  };
  // 写入目标的显示名：一份工具的几份配置带各自的名字（Qoder IDE / Qoder CLI）。
  const targetName = (target) => {
    const item = byTarget(target);
    if (!item) return target;
    const entries = (overview[item.type] ?? {}).entries ?? [];
    const place = entries.find((entry) => entry.target === target);
    return item.name + (place?.label ? ` ${place.label}` : "");
  };
  const configs = {
    claudeCode: `${U}.claude.json`, codex: `${U}.codex\\config.toml`, trae: `${U}AppData\\Roaming\\Trae\\User\\mcp.json`,
    cursor: `${U}.cursor\\mcp.json`, claude: `${U}AppData\\Roaming\\Claude\\claude_desktop_config.json`, opencode: `${U}.config\\opencode\\opencode.json`,
    "custom:team-1": "D:\\team-agent\\mcp.json",
    "qoder.ide": `${U}.qoder\\mcp.json`, "qoder.cli": `${U}.qoder\\settings.json`, dsh: `${U}.dsh\\cordis.patch.yml`,
  };
  // 一份配置的界面状态：可写、只读、待核实、不支持。路径对没装上的工具也给出来。
  const entry = (target, label, writable, reason) => ({ target, label, configPath: configs[target] ?? null, defaultPath: configs[target] ?? null, writable, reason });
  const overview = {
    claudeCode: { state: "writable", reason: null, entries: [entry("claudeCode", "", true, null)] },
    codex: { state: "writable", reason: null, entries: [entry("codex", "", true, null)] },
    trae: { state: "writable", reason: null, entries: [entry("trae", "", true, null)] },
    opencode: { state: "writable", reason: null, entries: [entry("opencode", "", true, null)] },
    cursor: { state: "writable", reason: null, entries: [entry("cursor", "", true, null)] },
    devin: { state: "writable", reason: null, entries: [entry("devin", "", true, null)] },
    antigravity: { state: "writable", reason: null, entries: [entry("antigravity", "", true, null)] },
    mimocode: { state: "writable", reason: null, entries: [entry("mimocode", "", true, null)] },
    alma: { state: "writable", reason: null, entries: [entry("alma", "", true, null)] },
    kiro: { state: "writable", reason: null, entries: [entry("kiro", "", true, null)] },
    qoder: { state: "writable", reason: null, entries: [entry("qoder.ide", "IDE", true, null), entry("qoder.cli", "CLI", true, null)] },
    qoderCn: { state: "writable", reason: null, entries: [entry("qoderCn.ide", "IDE", true, null), entry("qoderCn.cli", "CLI", true, null)] },
    dsh: { state: "readonly", reason: "配置是 YAML 补丁，还不能保住注释和 !!js 表达式，暂时只能导入", entries: [entry("dsh", "", false, "配置是 YAML 补丁，还不能保住注释和 !!js 表达式，暂时只能导入")] },
    hermes: { state: "readonly", reason: "配置是 YAML，还不能保住注释，暂时只能导入", entries: [entry("hermes", "", false, "配置是 YAML，还不能保住注释，暂时只能导入")] },
    claude: { state: "unverified", reason: "Windows 的 MSIX 安装可能读另一份配置文件，待实测", entries: [] },
    xiaomiMimo: { state: "unverified", reason: "引擎目录里的配置没有 mcp 字段，是否和 MiMo Code 共用待实测", entries: [] },
    claudeCowork: { state: "unsupported", reason: "没有自己的用户级 MCP 配置，本机服务在 Claude 桌面版里设置", entries: [] },
    orcaBots: { state: "unsupported", reason: "Bot 彼此隔离，请用 orca bot tools 管理", entries: [] },
    cherryStudio: { state: "unsupported", reason: "MCP 存在应用自己的数据库里，暂不支持读写", entries: [] },
  };
  const NO_MCP = { state: "unsupported", reason: null, entries: [] };
  const presets = ({ includeHidden = false } = {}) => [
    ...listAgents(includeHidden).filter((item) => item.type !== "custom").map((item) => ({
      type: item.type, name: item.name, status: item.type === "opencode" && !state.healed ? "unreadable" : "detected", inMainList: !hiddenIds.includes(item.id), hidden: hiddenIds.includes(item.id), agentIds: [item.id],
      skillsPath: item.skillsPath, mcpConfigPath: configs[item.type] ?? null, mcpWritable: (overview[item.type] ?? NO_MCP).state === "writable",
      mcp: overview[item.type] ?? NO_MCP,
      message: item.type === "opencode" && !state.healed ? "opencode.json 第 14 行缺少逗号" : null,
    })),
    ...(agents.some((item) => item.type === "cherryStudio") ? [] : [{ type: "cherryStudio", name: "Cherry Studio", status: "notDetected", inMainList: false, hidden: false, agentIds: [], skillsPath: `${U}AppData\\Roaming\\CherryStudio\\Data\\Skills`, mcpConfigPath: null, mcpWritable: false, mcp: overview.cherryStudio, message: null }]),
  ];

  // —— 资源库 ——
  const FILES = ["SKILL.md", "references/checklist.md", "scripts/run.py"];
  const revision = (name, version, minutes, origin, integrity = "ok") => ({
    revision: rev(`${name}@${version}`), importedAt: ago(minutes), origins: [origin], integrity, distributable: integrity === "ok",
    writeProtected: name !== "pdf-tools" || version !== "2.1.0", distributableTo: ["claudeCode", "codex", "trae", "cursor", "claude"], pendingTargets: [],
    files: FILES.map((path) => ({ path, sha256: hash(name + version + path), size: 800 + path.length * 37 })),
    verifications: [
      { revision: rev(`${name}@${version}`), target: "claudeCode", targetName: "Claude Code", status: "passed", method: "automatic", structure: { ok: true, reasons: [] }, content: { flags: [{ path: "scripts/run.py", kinds: ["executable"], change: "added" }] }, load: { status: "recognized", skills: [name] }, recordedAt: ago(minutes - 5), targetConfigured: true },
      { revision: rev(`${name}@${version}`), target: "cursor", targetName: "Cursor", status: "passed", method: "manual", note: "列表里能看到", structure: { ok: true, reasons: [] }, content: { flags: [] }, load: { status: "manual", skills: [] }, recordedAt: ago(minutes - 9), targetConfigured: true },
    ],
  });
  const git = { source: { sourceUrl: "https://github.com/example/skill-pack", relativePath: "skills", ref: "main", commit: "8f3c2a91d4e7b605" } };
  const folder = { folder: `${U}Documents\\skills` };
  const zip = { archive: { path: `${U}Downloads\\skill-pack.zip`, entry: "." } };
  const ROWS = [
    ["pdf-tools", "文档", "提取、合并、拆分 PDF，给扫描件补上可搜索的文字层。", "2.3.0 2.2.1 2.1.0", git, true],
    ["meeting-notes", "文档", "把录音转写整理成有结论、有负责人的会议纪要。", "1.4.0 1.3.2", folder],
    ["release-notes", "文档 写作", "按提交记录写面向用户的版本说明，自动归并琐碎改动。", "1.5.0 1.4.1 1.3.0", git],
    ["sql-helper", "数据", "解释慢查询、改写 SQL，并在只读连接上验证结果。", "1.3.0 1.2.0", git],
    ["ui-review", "设计 开发", "对照设计规范走查界面，给出带截图位置的修改清单。", "3.1.0 3.0.2", git, true],
    ["data-clean", "数据", "识别表格里的缺失、重复和单位混用，生成可复核的清洗脚本。", "0.9.2 0.9.0", folder],
    ["git-flow", "开发", "按团队约定拆分提交、起分支名、写合并说明。", "2.0.1 1.9.0", git],
    ["api-mock", "开发", "从接口描述生成可运行的模拟服务和边界用例。", "1.1.0", zip],
    ["brand-voice", "写作", "按品牌语气改写文案，并指出偏离的句子。", "1.2.0 1.1.0", folder],
    ["slide-maker", "文档 设计", "把长文拆成一页一个观点的演示稿大纲与备注。", "2.2.0 2.1.0", zip],
    ["log-triage", "运维", "从日志里定位首个异常，画出影响时间线。", "1.0.3 1.0.0", git],
    ["i18n-check", "开发 写作", "找出漏翻、占位符不一致和被截断的文案。", "0.8.0 0.7.4", git],
    ["chart-studio", "数据 设计", "根据数据特征选择图形，并给出可访问的配色。", "1.6.0", folder],
    ["test-writer", "开发", "先写失败用例，再补最小实现，保留测试意图。", "2.4.0 2.3.0", git],
    ["email-draft", "写作", "按收件人关系起草邮件，附一句话版本。", "1.0.1", folder],
    ["k8s-runbook", "运维", "按手册排查集群问题，所有变更命令先给出预演。", "1.4.0 1.3.1", zip],
    ["figma-handoff", "设计", "把设计稿标注转成组件清单与尺寸变量。", "1.0.0", folder],
    ["prompt-kit", "", null, "0.3.0", folder],
    ["web-clipper", "文档", "抓取网页正文，去掉广告并保留引用出处。", "1.2.2 1.2.0", git],
    ["invoice-ocr", "数据", "识别发票字段并与合计金额互相校验。", "0.6.1 0.6.0", zip, false, "mismatch"],
  ];
  const variant = (name, skill, versions, origin, targets, index, integrity) => ({
    name, targets,
    recommended: { version: versions[0], versionInferred: false, revision: rev(`${skill}@${versions[0]}`), mode: index % 3 ? "auto" : "manual", setAt: ago(1800 + index * 90) },
    versions: versions.map((version, at) => ({ version, versionInferred: false, revisions: [revision(skill, version, 1900 + at * 26_000 + index * 700, origin, at === 0 ? integrity : "ok")] })),
  });
  const skills = ROWS.map(([name, cats, description, versions, origin, lite, integrity], index) => ({
    name, description,
    categories: cats ? cats.split(" ").map((entry) => ({ name: entry, locked: index % 5 === 0 })) : [],
    categoriesLocked: Boolean(cats) && index % 5 === 0,
    variants: [variant("general", name, versions.split(" "), origin, [], index, integrity ?? "ok"), ...(lite ? [variant("lite", `${name}-lite`, ["2.2.0"], origin, ["codex"], index)] : [])],
  }));
  const categories = ["开发", "文档", "数据", "设计", "写作", "运维"];
  const links = { claudeCode: ["开发", "文档", "数据", "运维"], codex: ["开发", "运维"], trae: ["开发"], "custom:team-1": ["开发", "运维"], cursor: ["开发", "设计"], claude: ["文档", "写作"], claudeCowork: ["文档", "写作"], opencode: [] };

  const skillBy = (name) => skills.find((skill) => skill.name === name);
  /** 列表和详情都不带文件清单与只读核对，和真实后端一致。 */
  const withoutFields = (skill, fields) => ({ ...skill, variants: skill.variants.map((entry) => ({ ...entry, versions: entry.versions.map((version) => ({ ...version, revisions: version.revisions.map((item) => Object.fromEntries(Object.entries(item).filter(([field]) => !fields.includes(field)))) })) })) });
  const general = (skill) => skill.variants[0];
  const installs = [];
  const record = (skill, target, version, extra = {}) => ({
    skill, target, targetName: byTarget(target).name, agentId: byTarget(target).id, variant: "general", selection: "auto", mode: "recommended", version,
    revision: rev(`${skill}@${version}`), fingerprint: rev(`${skill}@${version}`), method: "junction", path: `${byTarget(target).skillsPath}\\${skill}`, installedAt: ago(4000), ...extra,
  });
  for (const [target, wanted] of Object.entries(links))
    for (const skill of skills)
      if (skill.name !== "invoice-ocr" && skill.categories.some((category) => wanted.includes(category.name))) installs.push(record(skill.name, target, general(skill).recommended.version));
  const older = (target, skill, version, mode) => Object.assign(installs.find((item) => item.target === target && item.skill === skill), { version, revision: rev(`${skill}@${version}`), ...(mode && { mode }) });
  const drop = (target, skill) => installs.splice(installs.findIndex((item) => item.target === target && item.skill === skill), 1);
  older("claudeCode", "pdf-tools", "2.2.1"); older("claudeCode", "release-notes", "1.4.1"); older("claudeCode", "sql-helper", "1.2.0", "pinned");
  older("claude", "pdf-tools", "2.2.1"); older("codex", "git-flow", "1.9.0"); older("cursor", "test-writer", "2.3.0"); older("claudeCowork", "brand-voice", "1.1.0", "pinned");
  drop("cursor", "ui-review"); drop("cursor", "figma-handoff"); drop("codex", "k8s-runbook");
  installs.push(record("sql-helper", "cursor", "1.3.0"), record("prompt-kit", "codex", "0.3.0"));

  // 磁盘上有、但没有安装记录的副本：和 installs 分开，接管只改这里的状态，登记后才进 installs。
  const onDisk = (skill, target, extra = {}) => ({ skill, target, dir: skill, takenOver: false, link: undefined, ...extra });
  const disk = [
    onDisk("quick-notes", "claudeCode"),
    onDisk("chart-studio", "codex", { link: `${U}Documents\\skills\\chart-studio` }),
    ...(machine ? [onDisk("plain-words", "shared", { foreign: true }), onDisk("plain-words", "claudeCode", { foreign: true, link: `${COMMONS.skillsPath}\\plain-words` }), onDisk("alma-notes", "claudeCode", { foreign: true })] : []),
  ];
  if (machine) {
    hiddenIds.push("opencode:1");
    installs.push(record("web-clipper", "shared", "1.2.0", { requestedBy: ["codex"] }));
    links.devin = [];
  }
  const diskPath = (item) => `${byTarget(item.target).skillsPath}\\${item.dir}`;
  const localCopy = (item) => ({
    skill: item.skill, target: item.target, targetName: byTarget(item.target).name, agentId: byTarget(item.target).id, rootId: rootOf(item.target), path: diskPath(item), link: item.link,
    state: !skillBy(item.skill) ? "unmanaged" : item.link ? "linked" : "registrable", inLibrary: Boolean(skillBy(item.skill)), sameContent: skillBy(item.skill) ? true : undefined, takenOver: item.takenOver,
    reason: !skillBy(item.skill) ? "未接管：资源库里没有这个 Skill；想统一管理，请先接管，原件保持不变"
      : item.link ? `外部链接，只读显示：指向 ${item.link}；更新和卸载会改到原件，所以不登记，原件和链接保持不变`
      : item.takenOver ? "已接管，登记后由本程序管理更新和卸载" : "内容和资源库里的相同，但还没有接管；先接管，再登记",
  });
  const registerPreview = () => issue("tr", disk.filter((item) => item.takenOver && !item.link && (item.target === "shared" || isShown(item.target))).map((item) => ({
    id: `${item.skill}@${item.target}#${item.dir}`, skill: item.skill, target: item.target, targetName: byTarget(item.target).name, agentId: byTarget(item.target).id, path: diskPath(item),
    action: "register", status: item.blocked ? "blocked" : "ready", cause: `接管登记：${byTarget(item.target).name} 中的 ${diskPath(item)} 已接管，待确认；勾选后登记为本程序管理`,
    reason: item.blocked, sharedRoot: item.target === "shared", affected: item.target === "shared" ? affected() : undefined,
    variant: "general", version: "1.0.0", revision: rev(`${item.skill}@1.0.0`), observed: "dir", selectable: !item.blocked, defaultSelected: false,
  })));

  // —— 目录与计数 ——
  const rootOf = (target) => `root:${target}`;
  const affected = () => SHARING.map((target) => ({ target, targetName: byTarget(target).name, agentId: byTarget(target).id, hidden: hiddenIds.includes(byTarget(target).id) }));
  /** 装到哪里：共用目录的工具，自己目录里没有单独一份时用共享目录。 */
  const placeOf = (skill, target) => (SHARING.includes(target) && !installs.some((item) => item.skill === skill && item.target === target) && !disk.some((item) => item.skill === skill && item.target === target) ? "shared" : target);
  const SYSTEM = machine ? ["imagegen", "openai-docs", "skill-creator"] : [];
  const readonlyCopy = (skill, target, state, path) => ({ skill, target, targetName: byTarget(target)?.name, agentId: byTarget(target)?.id, rootId: `root:${target}:${state}`, path, state, inLibrary: false, takenOver: false, reason: "只读显示" });
  const readonlyCopies = () => (machine ? [
    ...SYSTEM.map((name) => readonlyCopy(name, "codex", "system", `${U}.codex\\skills\\.system\\${name}`)),
    ...Array.from({ length: 15 }, (_, index) => readonlyCopy(`mimo-engine-${index + 1}`, "xiaomiMimo", "builtin", `${ENGINE}\\mimo-engine-${index + 1}`)),
    ...agents.filter((item) => item.type === "orcaBots").map((item) => ({ ...readonlyCopy(`${item.id.split(":")[1]}-skill`, "orcaBots", "isolated", `${item.skillsPath}\\one`), targetName: item.name, agentId: item.id, rootId: `root:${item.id}` })),
  ] : []);
  const harnessRow = (item) => {
    const target = targetOf(item);
    const readonly = ["xiaomiMimo", "orcaBots"].includes(item.type);
    const kinds = readonly ? [[item.type === "xiaomiMimo" ? "root:xiaomiMimo:builtin" : `root:${item.id}`, item.type === "xiaomiMimo" ? "builtin" : "own"]]
      : [[rootOf(target), "own"], ...(SHARING.includes(target) ? [["root:shared", "shared"]] : []), ...(machine && target === "codex" ? [["root:codex:system", "system"]] : [])];
    const seen = new Map();
    const here = (rootId) => [...installs.filter((entry) => rootOf(entry.target) === rootId), ...disk.filter((entry) => rootOf(entry.target) === rootId).map((entry) => ({ ...entry, path: diskPath(entry) }))];
    for (const [rootId, kind] of kinds) for (const entry of here(rootId)) if (!seen.has(entry.skill)) seen.set(entry.skill, { kind, path: entry.path, unmanaged: !skillBy(entry.skill) });
    const list = [...seen.values()];
    const own = item.type === "orcaBots" ? 1 : list.filter((entry) => entry.kind === "own").length;
    const shared = list.filter((entry) => entry.kind === "shared").length;
    return {
      target, targetName: item.name, agentId: item.id, skillsPath: item.skillsPath, supported: !readonly && item.type !== "cherryStudio", writable: !readonly, isolated: item.type === "orcaBots",
      installStrategy: SHARING.includes(target) ? "shared" : "own",
      readRoots: kinds.map(([rootId, kind], index) => ({ rootId, kind, priority: index + 1, verified: "实测", path: kind === "shared" ? COMMONS.skillsPath : kind === "system" ? `${item.skillsPath}\\.system` : item.skillsPath })),
      counts: { total: own + shared, direct: own, shared, foreign: 0, unmanaged: list.filter((entry) => entry.unmanaged).length, system: target === "codex" ? SYSTEM.length : 0, builtin: item.type === "xiaomiMimo" ? 15 : 0 },
      skills: list.map((entry) => entry.path),
      warnings: item.type === "devin" ? [{ kind: "unscanned", path: `${U}.config\\devin\\skills`, message: "不在 Devin 实际扫描路径：这里的内容 Devin 读不到，本程序不移动也不删除" }] : [],
    };
  };
  const roots = () => (machine ? [{ id: "root:shared", path: COMMONS.skillsPath, kind: "shared", writable: true, exists: true }] : []);
  const notices = () => (machine ? [["hermes", "HermesStudio"], ["kiro", "KiroCrew"]].map(([target, targetName]) => ({ target, targetName, message: "已检测到桌面端，未发现本地 Skills 目录" })) : []);
  const stalePreview = () => ({ executed: false, previewId: id("st", state.stale), items: state.stale });

  // —— MCP ——
  const server = (name, transport, extra) => ({
    formatVersion: 1, name, transport, command: null, args: [], env: {}, url: null, headers: {}, secrets: [], localPaths: [], origin: "manual", addedAt: ago(9000),
    missingSecrets: [], missingLocalPaths: [], localPathValues: {}, writable: true, ...extra,
  });
  const mcp = [
    server("github", "http", { url: "https://api.githubcopilot.com/mcp/", headers: { Authorization: "<secret:headers.Authorization>" }, secrets: ["headers.Authorization"], origin: "scan" }),
    server("filesystem", "stdio", { command: "npx", args: ["-y", "@modelcontextprotocol/server-filesystem", "<local:args[2]>"], localPaths: ["args[2]"], localPathValues: { "args[2]": `${U}Notes` }, origin: "scan" }),
    server("postgres", "stdio", { command: "uvx", args: ["postgres-mcp", "--access-mode=restricted"], env: { DATABASE_URI: "<secret:env.DATABASE_URI>" }, secrets: ["env.DATABASE_URI"], missingSecrets: ["env.DATABASE_URI"], writable: false, origin: "sync" }),
    server("figma", "sse", { url: "http://127.0.0.1:3845/sse" }),
    server("browser-tools", "stdio", { command: "<local:command>", args: ["--headless", "--port=9223"], localPaths: ["command"], missingLocalPaths: ["command"], writable: false, origin: "sync" }),
    server("sentry", "http", { url: "https://mcp.sentry.dev/mcp" }),
  ];
  const mcpInstalls = [];
  const placeMcp = (name, target) => mcpInstalls.push({ server: name, target, targetName: byTarget(target).name, configPath: configs[target], inLibrary: name !== "skills-manager" });
  for (const [name, targets] of Object.entries({ github: ["claudeCode", "codex", "trae"], filesystem: ["claudeCode", "codex", "trae", "custom:team-1"], figma: ["claudeCode", "trae"], sentry: ["claudeCode", "custom:team-1"], "skills-manager": ["claudeCode"] }))
    targets.forEach((target) => placeMcp(name, target));

  // —— 待批准、冲突、待审 ——
  const FS = ["-y", "@modelcontextprotocol/server-filesystem"];
  const requests = [
    {
      id: "7f3a91c2d4e5", operation: "library-mcp-distribute", title: "把资源库中的 MCP 服务写入或移出 Harness", summary: "更新 Codex 里 MCP 服务「filesystem」的启动配置",
      reasons: ["Codex 中 MCP 服务「filesystem」的启动命令、参数或连接信息会变化"], entry: "mcp", createdAt: ago(6), status: "pending",
      preview: {
        previewId: "mp-demo", selected: ["filesystem@codex"],
        items: [{ id: "filesystem@codex", server: "filesystem", targetName: "Codex", action: "update", cause: "更新 Codex 中的 filesystem", configPath: configs.codex, launch: { before: { command: "npx", args: [...FS, `${U}Notes`] }, after: { command: "npx", args: [...FS, `${U}`.slice(0, -1), "--allow-write"] } } }],
      },
    },
    {
      id: "2c08e4b71a90", operation: "library-import", title: `从 ${U}Downloads\\k8s-runbook.zip 导入 1 项到资源库`, summary: "把 k8s-runbook 1.5.0 加入资源库，会带来脚本变化和权限变化",
      reasons: ["Skill「k8s-runbook」的新修订涉及可执行文件变化：scripts/drain.sh、scripts/rollback.sh", "Skill「k8s-runbook」的新修订涉及权限声明变化（SKILL.md 元数据）"], entry: "cli", createdAt: ago(41), status: "pending",
      preview: {
        outcome: { imported: [{ skill: "k8s-runbook", version: "1.5.0" }] }, changes: [{ path: "library/library.json", change: "modified" }],
        contentChanges: [{
          skill: "k8s-runbook", variant: "general", version: "1.5.0", newSkill: false, fileCount: 5,
          permissions: { before: { "allowed-tools": "Read, Grep" }, after: { "allowed-tools": "Read, Grep, Bash(kubectl:*)", hooks: [{ command: "curl -H <hidden:hooks> https://example.invalid" }] } },
          files: [
            { path: "SKILL.md", change: "modified", executable: false, size: 1204 }, { path: "references/cluster.md", change: "unchanged", executable: false, size: 640 },
            { path: "scripts/drain.sh", change: "added", executable: true, size: 420 }, { path: "scripts/old.sh", change: "removed", executable: true, size: 88 }, { path: "scripts/rollback.sh", change: "modified", executable: true, size: 512 },
          ],
        }],
      },
    },
    { id: "91bd07aa0001", operation: "library-upstream-check", title: "应用上游更新", summary: "把 git-flow 2.0.1 加入资源库", reasons: [], entry: "cli", createdAt: ago(1530), status: "approved", decidedAt: ago(1500), preview: {} },
    { id: "5a17c2aa0002", operation: "draft-promote", title: "把草稿 git-flow 入库", summary: "把草稿 git-flow 入库", reasons: [], entry: "mcp", createdAt: ago(2900), status: "invalid", error: "申请之后内容或目标发生了变化，这个申请已失效，未做任何改动；请重新发起", preview: {} },
  ];
  const side = (device, value, minutes) => ({ device, value, stampAt: ago(minutes) });
  const conflicts = [
    { id: "c1", category: "modify", kind: "recommended", key: "variant/pdf-tools/general/recommended", local: side("this", { version: "2.3.0", revision: rev("pdf-tools@2.3.0") }, 12), remote: [side("3f9a21c4d0", { version: "2.2.1", revision: rev("pdf-tools@2.2.1") }, 900)], detectedAt: ago(10), resolutions: ["local", "remote"] },
    { id: "c2", category: "sameName", kind: "sameName", key: null, skill: "data-clean", local: null, remote: [side("3f9a21c4d0", { revisions: [rev("x")] }, 700)], detectedAt: ago(10), resolutions: ["decide"] },
    { id: "c3", category: "deleteModify", kind: "skillTombstone", key: null, skill: "i18n-check", local: side("this", { entries: [1, 2], modifiedKeys: { categories: 1 } }, 40), remote: [side("b07e55d1aa", null, 1200)], detectedAt: ago(10), resolutions: ["keep", "delete"] },
  ];
  const reviews = [
    { skill: "prompt-kit", kind: "newCategory", stage: "summary", suggestedCategories: [], proposedCategories: ["提示工程"], confidence: 0.86, reason: "内容以提示片段和评估清单为主，现有分类都不贴切。", attempts: 1, revision: rev("prompt-kit@0.3.0"), at: ago(90) },
    { skill: "chart-studio", kind: "lowConfidence", stage: "body", suggestedCategories: ["数据"], proposedCategories: [], confidence: 0.58, reason: "同时涉及图形选择与配色，也可能属于设计。", attempts: 1, revision: rev("chart-studio@1.6.0"), at: ago(91) },
    { skill: "web-clipper", kind: "failed", stage: "summary", suggestedCategories: [], proposedCategories: [], confidence: null, reason: "接口超时，没有得到结果。", attempts: 3, revision: rev("web-clipper@1.2.2"), at: ago(92) },
  ];
  const localEdits = {
    installs: [{ id: "test-writer@custom:team-1", skill: "test-writer", target: "custom:team-1", targetName: "团队终端", agentId: "team-1", path: "D:\\team-agent\\skills\\test-writer", method: "copy", revision: rev("test-writer@2.4.0"), state: "localModified", label: "本机修改", reason: "目录内容和安装时不同，已暂停更新和移除", diff: { added: ["references/fixtures.md"], removed: [], modified: ["SKILL.md"] }, options: ["keep", "save", "replace"], savedDrafts: [] }],
    revisions: [{ revision: rev("invoice-ocr@0.6.1"), skill: "invoice-ocr", variant: "general", version: "0.6.1", state: "mismatch", diff: { added: [], removed: [], modified: ["scripts/run.py"] }, affectedInstalls: ["invoice-ocr@codex"], restoreSources: [{ kind: "remote" }], restorable: true, reason: "", options: ["import", "restore"], importedDrafts: [] }],
    backups: [],
  };
  const sync = {
    configured: true, endpoint: "https://s3.example.com", bucket: "team-skills", region: "us-east-1", encrypt: true, prefix: "skills-manager-v2/", intervalMinutes: 15, hasAccessKeyId: true, hasSecretAccessKey: true, hasPassword: true,
    deviceId: "this", lastRunAt: ago(2), lastError: null, pendingReview: [{ revision: rev("log-triage@1.0.3"), skill: "log-triage", variant: "general", version: "1.0.3", findings: [{ rule: "secretAssignment", path: "references/sample.log", line: 218, reason: "疑似机密赋值", excerpt: "demo…(共 24 字符)" }] }],
    excludedRevisions: [], decisions: [], pendingUploadCount: 0, pendingUploads: [], sameNameConflictCount: 1, sameNameConflicts: [],
  };
  const drafts = [
    { id: "dr-git-flow-1", name: "git-flow", path: `${U}AppData\\Local\\skill-sync-manager\\drafts\\dr-git-flow-1\\content`, createdAt: ago(2880), expiresAt: later(5), expiringSoon: false, source: { kind: "revision", revision: rev("git-flow@2.0.1"), skill: "git-flow", variant: "general", version: "2.0.1" }, fingerprint: rev("d1"), passedTargets: ["Codex"] },
    { id: "dr-ui-review-1", name: "ui-review", path: `${U}AppData\\Local\\skill-sync-manager\\drafts\\dr-ui-review-1\\content`, createdAt: ago(8640), expiresAt: later(1), expiringSoon: true, source: { kind: "folder", folder: `${U}Documents\\ui-review` }, fingerprint: rev("d2"), passedTargets: [] },
  ];
  const trash = [
    { id: "skill:old-scraper", kind: "skill", skill: "old-scraper", deletedAt: ago(10_000), expiresAt: later(23), expired: false },
    { id: "version:slide-maker:2.0.0", kind: "version", skill: "slide-maker", variant: "general", version: "2.0.0", deletedAt: ago(27_000), expiresAt: later(11), expired: false, protectedRevisions: [{ revision: rev("a"), reasons: ["Cursor 仍在使用"] }] },
    { id: "version:log-triage:0.9.0", kind: "version", skill: "log-triage", variant: "general", version: "0.9.0", deletedAt: ago(45_000), expiresAt: ago(100), expired: true },
  ];
  const MAINTENANCE = [
    ["skills-manager-variant", "为资源库里的 Skill 创建或修改变体", { claudeCode: "current", codex: "upgradable" }],
    ["skills-manager-import", "把文件夹、ZIP 或 Git 仓库里的 Skill 导入资源库，并逐个处理同名归并", { claudeCode: "current", codex: "upgradable" }],
    ["skills-manager-update", "检查上游更新、批量更新本机安装，固定、取消固定、回退", { claudeCode: "current" }],
    ["skills-manager-classify", "查看待分类与待审建议、提出分类建议并按关联分发", { claudeCode: "modified" }],
    ["skills-manager-mcp", "维护 MCP 服务：导入、新增、改启动命令、补填、写入或移出 Harness", {}],
  ];
  const state = { healed: false, aiKey: true, edits: 0, updated: false, maintenance: Object.fromEntries(MAINTENANCE.map(([name, , on]) => [name, { ...on }])), verified: [], kept: [],
    stale: machine ? Array.from({ length: 18 }, (_, index) => ({ id: `st-${index}`, kind: "installs", kindName: "旧版安装记录", skill: `old-skill-${index + 1}`, agentId: "cursor:1", harnessName: "Cursor", path: `${U}.cursor\\skills\\old-skill-${index + 1}`, label: "记录已失效", reason: "这个位置已经没有内容；记录不再起作用，也不会据此重新分发", selectable: true, defaultSelected: false })) : [] };

  // —— 预览 ——
  const fail = (text) => { throw text; };
  const id = (prefix, value) => `${prefix}-${hash(JSON.stringify(value)).slice(0, 32)}`;
  const issue = (prefix, items, extra = {}) => ({ executed: false, previewId: id(prefix, [items, extra.conflicts]), groups: [], items, conflicts: [], ...extra });
  const check = (preview, args) => {
    if (args.previewId !== preview.previewId) fail("预览生成后资源库或目标发生了变化，预览编号已失效，需要重新确认");
    const chosen = new Set(preview.items.filter((item) => item.selectable && (args.select.includes(item.id) || (item.defaultSelected && !args.deselect.includes(item.id)))).map((item) => item.id));
    for (const conflict of preview.conflicts ?? []) if (conflict.items.filter((item) => chosen.has(item)).length !== 1) fail(`目录 ${conflict.path} 有多个来源，必须选择其一才能继续`);
    return chosen;
  };
  const execute = (preview, chosen, run) => {
    const items = preview.items.map((item) => {
      if (!chosen.has(item.id)) return { ...item, result: "skipped" };
      run(item);
      return { ...item, result: "succeeded" };
    });
    return { ...preview, items, executed: true, summary: { succeeded: chosen.size, skipped: items.length - chosen.size, failed: 0 } };
  };
  const find = (skill, target) => installs.find((item) => item.skill === skill && item.target === target);
  const skillItem = (skill, target, action, cause, extra = {}) => {
    const place = placeOf(skill, target);
    const now = find(skill, place);
    const wanted = skillBy(skill) && general(skillBy(skill)).recommended;
    return {
      id: `${skill}@${target}`, target, targetName: byTarget(target).name, agentId: byTarget(target).id, path: `${byTarget(place).skillsPath}\\${skill}`, sharedRoot: place === "shared", affected: place === "shared" ? affected() : undefined, action, status: "ready", cause, observed: now?.fingerprint ?? "absent",
      method: target.startsWith("custom") ? "copy" : "junction", variant: "general", version: action === "remove" ? undefined : wanted?.version, revision: action === "remove" ? undefined : wanted?.revision, fromRevision: now?.revision,
      diff: action === "install" ? { added: FILES, removed: [], modified: [] } : action === "remove" ? { added: [], removed: FILES, modified: [] } : { added: [], removed: [], modified: ["SKILL.md", "scripts/run.py"] },
      selectable: true, defaultSelected: action !== "remove", ...extra,
    };
  };
  const applySkill = (item) => {
    const skill = item.skill ?? item.id.slice(0, item.id.lastIndexOf(`@${item.target}`));
    const place = placeOf(skill, item.target);
    const now = find(skill, place);
    if (now) installs.splice(installs.indexOf(now), 1);
    if (item.action !== "remove") installs.push(record(skill, place, item.version, now ? { mode: now.mode } : {}));
  };
  const updatesFor = (item) => item.mode !== "pinned" && skillBy(item.skill) && general(skillBy(item.skill)).recommended.version !== item.version;
  const linkPreview = () => {
    const items = [];
    for (const [target, wanted] of Object.entries(links)) {
      if (target === "opencode") continue;
      for (const skill of skills) {
        const belongs = skill.categories.some((category) => wanted.includes(category.name));
        const now = find(skill.name, placeOf(skill.name, target));
        const by = skill.categories.filter((category) => wanted.includes(category.name)).map((category) => category.name);
        if (belongs && !now) {
          if (skill.name === "invoice-ocr") items.push({ ...skillItem(skill.name, target, "install", `${byTarget(target).name} 关联了分类「${by[0]}」`, { status: "blocked", reason: "推荐修订的内容和指纹不符，不能分发", selectable: false, defaultSelected: false }), skill: skill.name, linkedBy: by, kept: false });
          else items.push({ ...skillItem(skill.name, target, "install", `${byTarget(target).name} 关联了分类「${by[0]}」，还没有安装 ${skill.name}`), skill: skill.name, linkedBy: by, kept: false });
        }
        if (!belongs && now && now.target !== "shared" && !state.kept.includes(`${skill.name}@${target}`)) items.push({ ...skillItem(skill.name, target, "remove", `${skill.name} 已不属于 ${byTarget(target).name} 关联的任何分类`), skill: skill.name, linkedBy: [], kept: false });
      }
    }
    return issue("lp", items, { links: [] });
  };
  const versionPreview = (args) => {
    const { operation, skills: names, targets } = args;
    if (operation === "update") {
      return issue("vp", installs.filter((item) => (!names.length || names.includes(item.skill)) && updatesFor(item)).map((item) =>
        skillItem(item.skill, item.target, "update", `变体 general 的推荐版本从 ${item.version} 变为 ${general(skillBy(item.skill)).recommended.version}`)), { operation });
    }
    const now = find(names[0], targets[0]) ?? fail("没有安装");
    const version = args.version ?? now.version;
    return issue("vp", [skillItem(names[0], targets[0], operation, operation === "rollback" ? `从 ${now.version} 换成 ${version}` : operation === "pin" ? `固定在 ${version}，不再跟随推荐` : "恢复跟随推荐版本", { version, revision: rev(`${names[0]}@${version}`) })], { operation });
  };
  const SHARED = `${U}.agents\\skills\\meeting-notes`;
  const distributionPreview = (args) => {
    const items = [
      ...args.targets.map((target) => (find(args.skill, placeOf(args.skill, target))
        ? skillItem(args.skill, target, "keep", "已经是推荐版本", { status: "alreadyInstalled", selectable: false, defaultSelected: false })
        : skillBy(args.skill).variants.length > 1 && target === "trae" && !args.choices[target]
          ? skillItem(args.skill, target, "install", "有多个变体都适用", { status: "needsChoice", candidates: ["general", "lite"], selectable: false, defaultSelected: false })
          : skillItem(args.skill, target, "install", `安装 ${args.skill} 到 ${byTarget(target).name}`, { variant: args.choices[target] ?? "general" }))),
      ...args.removes.map((target) => skillItem(args.skill, target, "remove", `从 ${byTarget(target).name} 移除 ${args.skill}`)),
      ...args.replaces.map((target) => skillItem(args.skill, target, "replace", "用资源库内容替换本机改动", { defaultSelected: false })),
    ];
    // meeting-notes 装到 Codex 和 Trae 时写进同一个目录。
    const seen = new Map();
    for (const item of items.filter((entry) => entry.sharedRoot && entry.selectable)) {
      const key = `${item.action}|${item.path}`;
      if (seen.has(key)) Object.assign(item, { status: "skipped", selectable: false, defaultSelected: false, reason: `和 ${seen.get(key)} 共用共享目录，随那一项一起变更，不重复执行` });
      else seen.set(key, item.targetName);
    }
    const both = !machine && args.skill === "meeting-notes" ? items.filter((item) => item.action === "install" && ["codex", "trae"].includes(item.target)) : [];
    if (both.length === 2) both.forEach((item) => Object.assign(item, { path: SHARED, defaultSelected: false }));
    return issue("dp", items, { skill: args.skill, conflicts: both.length === 2 ? [{ path: SHARED, items: both.map((item) => item.id) }] : [] });
  };
  const launchOf = (entry) => ({ transport: entry.transport, command: entry.command, args: entry.args.map((word) => entry.localPathValues[word.match(/^<local:(.+)>$/)?.[1]] ?? word), env: entry.env, url: entry.url, headers: entry.headers });
  const mcpPreview = (args) => issue("mp", [
    ...args.targets.map((pair) => {
      const [name, target] = pair.split("=");
      const entry = mcp.find((item) => item.name === name);
      const on = mcpInstalls.some((item) => item.server === name && item.target === target);
      const base = { id: `${name}@${target}`, server: name, target, targetName: targetName(target), agentId: byTarget(target).id, configPath: configs[target], missingSecrets: entry.missingSecrets, missingLocalPaths: entry.missingLocalPaths, observed: on ? "present" : "absent" };
      if (on) return { ...base, action: "keep", status: "unchanged", cause: "内容一致", selectable: false, defaultSelected: false };
      if (entry.transport === "sse" && target === "codex") return { ...base, action: "install", status: "blocked", cause: `写入 ${base.targetName}`, reason: "Codex 不支持 SSE 传输", selectable: false, defaultSelected: false };
      if (Object.keys(entry.headers).length && ["qoder.ide", "qoderCn.ide"].includes(target)) return { ...base, action: "install", status: "blocked", cause: `写入 ${base.targetName}`, reason: "Qoder IDE 的文档没有说明请求头写法，带请求头的服务先不写入", selectable: false, defaultSelected: false };
      if ((options.plaintext ?? []).includes(target)) {
        return { ...base, action: "install", status: "ready", cause: `把 ${name} 写入 ${base.targetName} 的配置`, launch: { before: null, after: launchOf(entry) },
          warning: `将明文写入密钥到配置文件：${targetName(target)} 不会展开 headers.Authorization 里的环境变量引用，勾选后会写入 GITHUB_TOKEN 的真实值`, plaintextFields: ["headers.Authorization"], selectable: true, defaultSelected: false };
      }
      return { ...base, action: "install", status: "ready", cause: `把 ${name} 写入 ${base.targetName} 的配置`, launch: { before: null, after: launchOf(entry) }, selectable: true, defaultSelected: true };
    }),
    ...args.removes.map((pair) => {
      const [name, target] = pair.split("=");
      const entry = mcp.find((item) => item.name === name);
      return { id: `${name}@${target}`, server: name, target, targetName: targetName(target), configPath: configs[target], missingSecrets: [], missingLocalPaths: [], observed: "present", action: "remove", status: "ready", cause: `从 ${targetName(target)} 的配置里移除 ${name}`, launch: entry && { before: launchOf(entry), after: null }, selectable: true, defaultSelected: false };
    }),
  ]);
  const applyMcp = (item) => {
    const at = mcpInstalls.findIndex((entry) => entry.server === item.server && entry.target === item.target);
    if (at >= 0) mcpInstalls.splice(at, 1);
    if (item.action !== "remove") placeMcp(item.server, item.target);
  };
  const selfPreview = (args) => issue("mp", [...args.targets.map((target) => [target, false]), ...args.removes.map((target) => [target, true])].map(([target, remove]) => ({
    id: `skills-manager@${target}`, server: "skills-manager", target, targetName: targetName(target), configPath: configs[target], missingSecrets: [], missingLocalPaths: [], observed: remove ? "present" : "absent", action: remove ? "remove" : "install", status: "ready",
    cause: remove ? "移除本程序的条目" : "写入本程序的 MCP 服务", launch: remove ? { before: { command: "D:\\Apps\\SkillsManager.exe", args: ["mcp"] }, after: null } : { before: null, after: { command: "D:\\Apps\\SkillsManager.exe", args: ["mcp"] } }, selectable: true, defaultSelected: !remove,
  })));
  const maintenancePreview = (args) => {
    const pairs = [...args.targets.map((pair) => [pair, true]), ...args.removes.map((pair) => [pair, false])];
    const list = pairs.length ? pairs : Object.entries(state.maintenance).flatMap(([name, on]) => Object.entries(on).filter(([, status]) => status === "upgradable").map(([target]) => [`${name}=${target}`, true]));
    return issue("ms", list.map(([pair, want]) => {
      const [name, target] = pair.split("=");
      const now = state.maintenance[name][target];
      const action = !want ? "remove" : now === "upgradable" ? "update" : now === "modified" ? "replace" : "install";
      return { id: `${name}@${target}`, skill: name, target, targetName: byTarget(target).name, path: `${byTarget(target).skillsPath}\\${name}`, action, cause: `${byTarget(target).name} 中的 ${name}：${action === "update" ? "从 0.9.0 升级到 1.0.0" : action === "remove" ? "移除 1.0.0" : action === "replace" ? "先备份，再换成自带的 1.0.0" : "安装 1.0.0"}`, reason: null, fromVersion: now ? (now === "upgradable" ? "0.9.0" : "1.0.0") : null, toVersion: want ? "1.0.0" : null, diff: { added: [], removed: [], modified: ["SKILL.md"] }, selectable: true, defaultSelected: action === "install" || action === "update" };
    }));
  };
  const applyMaintenance = (item) => {
    if (item.action === "remove") delete state.maintenance[item.skill][item.target];
    else state.maintenance[item.skill][item.target] = "current";
  };
  const upstreamPreview = () => issue("up", [["release-notes", "1.6.0", "updateAvailable"], ["ui-review", "3.2.0", "locallyModified"], ["log-triage", "1.0.3", "upToDate"]].map(([name, version, status]) => ({
    id: `${name}/general`, skill: name, variant: "general", source: git.source, status, reason: { updateAvailable: "来源有新版本", locallyModified: "资源库里的内容改过，跳过", upToDate: "与推荐修订一致" }[status],
    current: { version: general(skillBy(name)).recommended.version, versionInferred: false, revision: general(skillBy(name)).recommended.revision }, upstream: { commit: "a1b2c3d4e5f6a7b8", version, versionInferred: false, revision: rev(`${name}@${version}`), inLibrary: false, passedTargets: [] },
    added: ["references/new.md"], removed: [], modified: [{ path: "SKILL.md", summary: "+12 −3" }], selectable: status === "updateAvailable", defaultSelected: status === "updateAvailable",
  })), { skills: [] });

  const skillFile = (path) => {
    if (path === "SKILL.md") return "---\nname: demo\ndescription: 演示用的 Skill\nallowed-tools: Read, Grep\n---\n# 什么时候用\n\n- 用户直接提到这类工作，或给出了对应的文件\n- 需要**可以复核**的结果\n\n## 步骤\n\n1. 确认输入的位置和想要的结果\n2. 先预演，把会改动的内容列给用户看\n3. 确认后执行，再对照 `references/checklist.md` 核对\n\n```\npython scripts/run.py --dry-run\n```\n\n<script>window.__pwned = true</script>\n\n[链接](https://example.invalid)\n";
    return path.endsWith(".md") ? "# 交付前核对\n\n- 结果里写清输入来自哪里\n- 改动前保留一份原件\n" : "\"\"\"入口：先预演，再执行。\"\"\"\nimport argparse, pathlib\n\nparser = argparse.ArgumentParser()\nparser.add_argument(\"source\", type=pathlib.Path)\n";
  };
  const counts = () => ({
    categories: categories.map((name) => ({ name, skillCount: skills.filter((skill) => skill.categories.some((category) => category.name === name)).length, lockedSkillCount: skills.filter((skill) => skill.categoriesLocked && skill.categories.some((category) => category.name === name)).length })),
    uncategorizedCount: skills.filter((skill) => !skill.categories.length).length, skillCount: skills.length,
  });
  const take = (list, match, message = "没有找到") => {
    const at = list.findIndex(match);
    if (at < 0) fail(message);
    return list.splice(at, 1)[0];
  };
  const verification = (args, draft) => {
    if (["cursor", "claude", "team-1"].includes(args.target) && !args.manualResult) return { target: args.target, targetName: agents.find((item) => item.type === args.target || item.id === args.target).name, status: "pending", method: "manual", structure: { ok: true, reasons: [] }, content: { flags: [] }, load: { status: "manual", skills: [] }, recordedAt: ago(0), recorded: false, steps: ["打开工具的技能列表，必要时重启或刷新", "确认列表里有这个 Skill", "按说明试一次，看它能不能触发"] };
    if (draft) draft.passedTargets.push(args.target);
    return { target: args.target, targetName: args.target, status: args.manualResult ?? "passed", method: args.manualResult ? "manual" : "automatic", structure: { ok: true, reasons: [] }, content: { flags: [] }, load: { status: "recognized", skills: [] }, recordedAt: ago(0), recorded: true };
  };

  const MIGRATION = {
    status: "ready", notice: undefined,
    preview: {
      previewId: "mig-demo:1", backup: { path: `${U}AppData\\Local\\skill-sync-manager\\backups\\20261222T063600Z`, manifest: "manifest.json", reused: false },
      skills: [
        { legacyDir: "pdf-tools", legacyPath: `${U}skills\\pdf-tools`, skill: "pdf-tools", variant: "general", pendingGroup: null, version: "1.2.0", versionInferred: false, revision: rev("m1"), mergedWith: ["pdf-tools-copy"], source: { sourceUrl: "https://github.com/example/skill-pack" } },
        { legacyDir: "notes", legacyPath: `${U}skills\\notes`, skill: null, variant: null, pendingGroup: "g1", version: "1.0.0", versionInferred: true, revision: rev("m2"), mergedWith: [], materializedLinks: [{ path: "shared.md", target: "..\\shared.md" }] },
        { legacyDir: "notes-2", legacyPath: `${U}skills\\notes-2`, skill: null, variant: null, pendingGroup: "g1", version: "1.1.0", versionInferred: false, revision: rev("m3"), mergedWith: [] },
      ],
      nameConflicts: [{
        group: "g1", title: "notes", options: ["history", "variant", "separate"],
        members: [
          { revision: rev("m2"), primary: true, version: "1.0.0", versionInferred: true, legacyDirs: ["notes"], sources: [{ legacyDir: "notes", legacyPath: `${U}skills\\notes`, modifiedAt: ago(90_000) }] },
          { revision: rev("m3"), primary: false, version: "1.1.0", versionInferred: false, legacyDirs: ["notes-2"], sources: [{ legacyDir: "notes-2", legacyPath: `${U}skills\\notes-2`, modifiedAt: ago(20_000) }] },
        ],
        diffs: [{ base: rev("m2"), other: rev("m3"), otherLegacyDir: "notes-2", added: ["references/style.md"], removed: [], modified: [{ path: "SKILL.md", summary: "+4 −1", lineDiff: "- 整理笔记\n+ 整理笔记并标出负责人" }] }],
      }],
      categories: [{ legacySkill: "pdf-tools", legacyTag: "文档", category: "文档", locked: true }], harnessTags: [{ harness: "Codex", tags: ["工作"], localOnly: true, linkedCategories: [] }],
      unrecognized: [{ item: "old.bak", path: `${U}skills\\old.bak`, reason: "不是 Skill 目录" }],
    },
  };

  const handlers = {
    get_migration_preview: () => (options.migration === "ready" ? MIGRATION : options.migration === "error" ? fail("备份目录写不进去：磁盘已满") : { status: "notNeeded", notice: options.notice }),
    confirm_migration: (args) => { state.migrated = args; return { status: "migrated", library: "", skills: 3, revisions: 3, harnessTags: "" }; },
    get_migration_status: () => ({ libraryInitialized: true, legacyDataPresent: true, needsPreview: false, library: { path: `${U}AppData\\Local\\skill-sync-manager\\library`, createdAt: ago(27_000), backup: `${U}AppData\\Local\\skill-sync-manager\\backups\\20261203` } }),
    get_migration_rollback_plan: () => ({ backup: "b", harnessInstalls: installs.slice(0, 2).map((item) => ({ ...item, linked: true, next: "" })), mcpWrites: [{ server: "github", target: "codex", configPath: configs.codex, next: "" }], unreadableRecords: [] }),
    request_migration_rollback: () => undefined,
    get_initial_data: () => ({
      agents: listAgents(),
      hiddenAgents: listAgents(true).filter((item) => hiddenIds.includes(item.id)),
      skills: [...new Set([...skills, ...disk.map((item) => ({ name: item.skill }))].map((item) => item.name))].map((title) => {
        const copies = installs.filter((item) => item.skill === title).map((item) => ({ agentId: item.agentId, agentName: item.targetName, skillPath: item.path, title, version: item.version, isRegistered: !(title === "email-draft" && item.target === "claudeCowork" && !state.registered) }));
        copies.push(...disk.filter((item) => item.skill === title).map((item) => ({ agentId: byTarget(item.target).id, agentName: byTarget(item.target).name, skillPath: diskPath(item), title })));
        return { title, bestCopy: copies[0], copies, installedAgentIds: copies.map((copy) => copy.agentId), missingAgentIds: [], userTags: [] };
      }).filter((group) => group.copies.length),
    }),
    list_agents: ({ includeHidden }) => listAgents(includeHidden),
    list_harness_presets: presets,
    add_agent: ({ profile }) => {
      const at = agents.findIndex((item) => item.id === profile.id);
      const saved = { ...profile, id: profile.id || `${profile.type}:1`, name: profile.name || "Cherry Studio", skillsPath: profile.skillsPath || `${U}AppData\\Roaming\\CherryStudio\\Data\\Skills` };
      if (at >= 0) agents[at] = { ...agents[at], ...saved };
      else { agents.push(saved); links[targetOf(saved)] = []; }
      return saved;
    },
    set_agent_tags: ({ agentId, tags }) => (agents.find((item) => item.id === agentId).userTags = tags),
    hide_agent: ({ agentId }) => { if (!agents.some((item) => item.id === agentId)) fail(`找不到 Agent: ${agentId}`); if (!hiddenIds.includes(agentId)) hiddenIds.push(agentId); },
    unhide_agent: ({ agentId }) => { if (hiddenIds.includes(agentId)) hiddenIds.splice(hiddenIds.indexOf(agentId), 1); },
    get_harness_verification: ({ agentId, skill }) => ({ harnessId: agentId, harnessName: "团队终端", skillsPath: "", mcpConfigPath: null, skill, steps: ["打开团队终端并重新载入技能", "确认列表里有要验收的 Skill", "按说明触发一次"], records: state.verified }),
    record_harness_verification: ({ agentId, skill, result, note }) => { state.verified.unshift({ harnessId: agentId, skill, result, note, method: "manual", recordedAt: ago(0) }); return handlers.get_harness_verification({ agentId, skill }); },
    repair_claude_cowork_manifest: () => { state.registered = true; return { imported: 1, skipped: 0, message: "已把 email-draft 补登记到插件清单" }; },
    list_library_skills: () => ({ initialized: true, path: `${U}AppData\\Local\\skill-sync-manager\\library`, skills: skills.map((skill) => withoutFields(skill, ["files", "writeProtected", "verifications"])) }),
    get_library_skill: ({ name }) => withoutFields(skillBy(name) ?? fail(`资源库中没有名为「${name}」的 Skill`), ["files", "writeProtected"]),
    get_library_revision_files: ({ revision: wanted }) => {
      const found = skills.flatMap((skill) => skill.variants.flatMap((entry) => entry.versions.flatMap((version) => version.revisions))).find((item) => item.revision === wanted);
      return found ? { revision: wanted, files: found.files, writeProtected: found.writeProtected } : fail(`修订不存在：${wanted}`);
    },
    get_library_skill_history: ({ name }) => ({ skill: name, variants: skillBy(name).variants.map((entry) => ({ name: entry.name, targets: entry.targets, recommended: entry.recommended, history: entry.versions.flatMap((version) => version.revisions.map((item) => ({ version: version.version, versionInferred: false, revision: item.revision, importedAt: item.importedAt, origins: item.origins, integrity: item.integrity, distributable: item.distributable, recommended: entry.recommended.revision === item.revision, verification: { status: "passed", targets: item.verifications.map((record) => ({ target: record.target, targetName: record.targetName, status: record.status, method: record.method, recordedAt: record.recordedAt, targetConfigured: true })) } }))) })) }),
    set_library_recommended: ({ name, variant: variantName, version, revision: wanted }) => { const entry = skillBy(name).variants.find((item) => item.name === variantName); entry.recommended = { version, versionInferred: false, revision: wanted, mode: "manual", setAt: ago(0) }; return { status: "changed" }; },
    read_library_revision_file: ({ revision: wanted, path }) => ({ revision: wanted, path, size: 900, text: skillFile(path), truncated: false }),
    verify_library_revision: (args) => verification(args),
    list_drafts: () => ({ drafts, notices: [{ id: "dr-ui-review-1", name: "ui-review", expiresAt: later(1), message: "草稿 ui-review 还有 1 天到期，到期会自动清理" }], cleaned: [] }),
    get_draft: ({ id: wanted }) => { const draft = drafts.find((item) => item.id === wanted); return { ...draft, files: [{ path: "SKILL.md", sha256: "", size: 1200 }], verifications: draft.passedTargets.map((target) => ({ ...verification({ target, manualResult: "passed" }), stale: false })), promotable: draft.passedTargets.length > 0, blockers: draft.passedTargets.length ? [] : ["还没有通过任何目标的验证"], promoted: [] }; },
    create_draft: ({ revision: wanted }) => { const skill = skills.find((item) => item.variants.some((entry) => entry.versions.some((version) => version.revisions.some((one) => one.revision === wanted)))); const draft = { ...drafts[0], id: `dr-${skill.name}-new`, name: skill.name, createdAt: ago(0), expiresAt: later(7), source: { kind: "revision", revision: wanted, skill: skill.name, variant: "general", version: "1.0.0" }, passedTargets: [] }; drafts.unshift(draft); return draft; },
    import_draft: () => drafts[0],
    verify_draft: (args) => verification(args, drafts.find((item) => item.id === args.id)),
    promote_draft: ({ id: wanted }) => { const draft = take(drafts, (item) => item.id === wanted); return { status: "added", skill: draft.name, variant: "general", targets: [], version: "2.1.0", versionInferred: false, revision: rev("p"), newSkill: false, newVariant: false }; },
    list_library_installs: ({ skill }) => options.installsError ? fail(options.installsError) : ({ harnesses: listAgents().map(harnessRow), roots: roots(), notices: notices(), readonlyCopies: readonlyCopies(), installs: installs.filter((item) => (item.target === "shared" || isShown(item.target)) && (!skill || item.skill === skill)).map((item) => ({ ...item, rootId: rootOf(item.target) })), updateSuggestions: [],
      localCopies: disk.filter((item) => (item.target === "shared" || isShown(item.target)) && (!skill || item.skill === skill)).map(localCopy) }),
    preview_stale_records: stalePreview,
    clean_stale_records: ({ previewId, select }) => {
      const preview = stalePreview();
      if (previewId !== preview.previewId) fail("预览编号已失效，需要重新确认");
      state.stale = state.stale.filter((item) => !select.includes(item.id));
      return { ...preview, executed: true, removed: select.length, backup: `${U}AppData\\Local\\skill-sync-manager\\backups\\stale-records\\demo\\state.json` };
    },
    preview_takeover_registration: registerPreview,
    confirm_takeover_registration: (args) => {
      const preview = registerPreview();
      return execute(preview, check(preview, args), (item) => {
        installs.push(record(item.skill, item.target, item.version, { method: "copy", mode: "follow" }));
        disk.splice(disk.findIndex((copy) => diskPath(copy) === item.path), 1);
      });
    },
    preview_distribution: distributionPreview,
    confirm_distribution: (args) => { const preview = distributionPreview(args); return execute(preview, check(preview, args), (item) => { if (item.action === "replace") localEdits.installs = []; else applySkill(item); }); },
    preview_install_versions: versionPreview,
    confirm_install_versions: (args) => { const preview = versionPreview(args); return execute(preview, check(preview, args), (item) => { if (item.action === "update") return applySkill(item); const now = find(item.id.split("@")[0], item.target); Object.assign(now, { version: item.version, revision: item.revision, fingerprint: item.revision, mode: item.action === "unpin" ? "recommended" : "pinned" }); }); },
    preview_link_distribution: linkPreview,
    confirm_link_distribution: (args) => { if (state.staleLink) { state.staleLink = false; fail("预览生成后资源库发生了变化，预览编号已失效"); } const preview = linkPreview(); return execute(preview, check(preview, args), applySkill); },
    list_harness_category_links: () => ({ links: Object.entries(links).filter(([target]) => isShown(target)).map(([target, list]) => ({ target, targetName: byTarget(target).name, categories: list.map((name) => ({ name, exists: categories.includes(name) })), linkedInstalls: [], keptInstalls: state.kept.filter((item) => item.endsWith(`@${target}`)).map((item) => item.split("@")[0]) })) }),
    link_harness_categories: ({ target, categories: list }) => { links[target].push(...list); return {}; },
    unlink_harness_categories: ({ target, categories: list }) => { links[target] = links[target].filter((name) => !list.includes(name)); return {}; },
    keep_library_install: ({ skill, target }) => { state.kept.push(`${skill}@${target}`); return {}; },
    unkeep_library_install: ({ skill, target }) => { state.kept = state.kept.filter((item) => item !== `${skill}@${target}`); return {}; },
    list_library_categories: counts,
    add_library_category: ({ name }) => { if (categories.includes(name)) fail(`分类「${name}」已存在`); categories.push(name); return { status: "added", category: name }; },
    rename_library_category: ({ from, to }) => { categories[categories.indexOf(from)] = to; for (const skill of skills) for (const category of skill.categories) if (category.name === from) category.name = to; for (const list of Object.values(links)) if (list.includes(from)) list[list.indexOf(from)] = to; return { status: "renamed", from, to, skills: [] }; },
    delete_library_category: ({ name, confirmed }) => {
      const used = skills.filter((skill) => skill.categories.some((category) => category.name === name));
      const impact = { skills: used.map((skill) => ({ name: skill.name, locked: skill.categoriesLocked })), becomesUncategorized: used.filter((skill) => skill.categories.length === 1).map((skill) => skill.name), linkedHarnesses: Object.entries(links).filter(([, list]) => list.includes(name)).map(([target]) => byTarget(target).name) };
      if (!confirmed && used.length) return { status: "confirmationRequired", category: name, impact };
      categories.splice(categories.indexOf(name), 1);
      for (const skill of used) skill.categories = skill.categories.filter((category) => category.name !== name);
      return { status: "deleted", category: name, impact };
    },
    set_library_skill_categories: ({ skill, categories: list }) => { Object.assign(skillBy(skill), { categories: list.map((name) => ({ name, locked: true })), categoriesLocked: list.length > 0 }); return { status: "updated", skill, categories: list, locked: true }; },
    unlock_library_skill_categories: ({ skill }) => { skillBy(skill).categoriesLocked = false; return { status: "unlocked", skill, categories: [], locked: false }; },
    scan_library_import: ({ source }) => ({ source: { kind: source.startsWith("http") ? "git" : "folder", input: source, location: source, ref: "main", commit: "a1b2c3d4e5f6a7b8" }, skills: [{ path: "csv-diff", name: "csv-diff", description: "比较两份表格，按主键列出新增、删除和改动的行。", version: "1.0.0", location: `${source}\\csv-diff`, selected: false }, { path: "pdf-tools", name: "pdf-tools", description: "处理 PDF", version: "2.4.0", location: `${source}\\pdf-tools`, selected: false, existingSkill: "pdf-tools" },
      { path: "motion-kit", name: "motion-kit", description: "把页面录成短片。", version: "1.0.0", location: `${source}\\motion-kit`, selected: false, dependencies: [{ path: "scripts/node_modules", files: 5313 }] }] }),
    compare_library_import: ({ source, paths }) => ({ source: { kind: "folder", input: source, location: source }, items: paths.map((path) => ({ path, name: path, version: "2.4.0", versionInferred: false, revision: rev("n"), location: source, origin: folder, existingSkill: "pdf-tools", identical: null, options: ["history", "variant", "separate"], suggested: { variant: "import-1", separate: "pdf-tools-2" }, comparisons: [{ variant: "general", targets: [], version: "2.3.0", versionInferred: false, revision: rev("pdf-tools@2.3.0"), importedAt: ago(1900), origins: [git], integrity: "ok", added: ["references/ocr.md"], removed: ["scripts/merge.py"], modified: [{ path: "SKILL.md", summary: "+8 −2", lineDiff: "- 合并 PDF\n+ 合并与拆分 PDF" }] }] })) }),
    import_library_skills: ({ source, paths, decisions }) => {
      const imported = [];
      for (const path of paths) {
        const decision = decisions?.find((item) => item.path === path);
        const name = path === "pdf-tools" ? (decision?.choice === "separate" ? decision.name ?? "pdf-tools-2" : "pdf-tools") : path;
        if (!skillBy(name)) skills.unshift({ name, description: "比较两份表格，按主键列出新增、删除和改动的行。", categories: [], categoriesLocked: false, variants: [variant("general", name, ["1.0.0"], folder, [], 1, "ok")] });
        imported.push({ path, status: "added", skill: name, variant: "general", version: "1.0.0", versionInferred: false, revision: rev(name), newSkill: true, decision: decision?.choice ?? null });
      }
      return { source: { kind: "folder", input: source, location: source }, imported, pending: [] };
    },
    scan_harness_skills: () => ({ harnesses: [], warnings: [], skills: state.adopted ? [] : [...(machine ? [{ id: "h2", revision: rev("h"), name: "plain-words", description: "改写得更自然", version: null, harnesses: [{ id: "shared:1", name: "共享目录", type: "shared" }, { id: "claudeCode:1", name: "Claude Code", type: "claudeCode" }], copies: [{ harness: "shared:1", harnessName: "共享目录", path: `${COMMONS.skillsPath}\\plain-words`, status: "unmanaged" }, { harness: "claudeCode:1", harnessName: "Claude Code", path: `${U}.claude\\skills\\plain-words`, link: `${COMMONS.skillsPath}\\plain-words`, status: "externalLink" }], existingSkill: null, inLibrary: null, selected: false },
      { id: "h3", revision: rev("c"), name: "chart-studio", description: "图形选择", version: null, harnesses: [{ id: "codex:1", name: "Codex", type: "codex" }], copies: [{ harness: "codex:1", harnessName: "Codex", path: `${U}.codex\\skills\\chart-studio`, link: `${U}Documents\\skills\\chart-studio`, status: "externalLink" }], existingSkill: "chart-studio", inLibrary: { skill: "chart-studio", variant: "general", version: "1.6.0" }, selected: false },
      { id: "h5", revision: rev("k"), name: "team-kit", description: "团队工具包", version: null, harnesses: [{ id: "claudeCode:1", name: "Claude Code", type: "claudeCode" }], copies: [{ harness: "claudeCode:1", harnessName: "Claude Code", path: `${U}.claude\\skills\\team-kit`, link: "D:\\team\\kit", status: "unmanaged" }], existingSkill: null, inLibrary: null, selected: false, dependencies: [{ path: "node_modules", files: 1204 }] }] : []), { id: "h1", revision: rev("q"), name: "quick-notes", description: "随手记", version: null, harnesses: [{ id: "claudeCode:1", name: "Claude Code", type: "claudeCode" }], copies: [{ harness: "claudeCode:1", harnessName: "Claude Code", path: `${U}.claude\\skills\\quick-notes`, status: "unmanaged" }], existingSkill: null, inLibrary: null, selected: false }] }),
    take_over_harness_skills: ({ ids }) => {
      if (ids[0] === "h5") return { imported: [{ id: "h5", name: "team-kit", status: "added", skill: "team-kit", variant: "general", version: "1.0.0", versionInferred: true, revision: rev("k"), newSkill: true, decision: null, copies: [{ harness: "claudeCode:1", harnessName: "Claude Code", path: `${U}.claude\\skills\\team-kit`, link: "D:\\team\\kit", status: "externalLink" }] }], pending: [] }; state.adopted = true; disk.find((item) => item.skill === "quick-notes").takenOver = true; skills.push({ name: "quick-notes", description: "随手记", categories: [], categoriesLocked: false, variants: [variant("general", "quick-notes", ["1.0.0"], folder, [], 1, "ok")] }); return { imported: [{ id: "h1", name: "quick-notes", status: "added", skill: "quick-notes", variant: "general", version: "1.0.0", versionInferred: true, revision: rev("q"), newSkill: true, decision: null, copies: [] }], pending: [] }; },
    preview_library_upstream: upstreamPreview,
    confirm_library_upstream: (args) => { const preview = upstreamPreview(); const chosen = check(preview, args); return { ...preview, executed: true, items: preview.items.map((item) => ({ ...item, result: chosen.has(item.id) ? { status: "imported", reason: "已入库，待验证" } : { status: "skipped" } })), summary: { advanced: 0, imported: chosen.size, skipped: preview.items.length - chosen.size, failed: 0 } }; },
    get_library_sync_status: () => ({ ...sync, metadataConflicts: [] }),
    save_library_sync_config: ({ input }) => { state.syncInput = input; Object.assign(sync, { configured: true, endpoint: input.endpoint, bucket: input.bucket, region: input.region, encrypt: input.encrypt, intervalMinutes: input.intervalMinutes }); return sync; },
    test_library_sync_connection: () => ({ ok: true, endpoint: "", bucket: "", checks: { address: { status: "ok", message: "" }, credentials: { status: "ok", message: "" }, bucket: { status: "ok", message: "" } } }),
    run_library_sync: () => { sync.lastRunAt = ago(0); return { status: "ok", prefix: sync.prefix, encrypted: true, uploaded: [{ skill: "pdf-tools", variant: "general", version: "2.3.0", revision: rev("u") }], downloaded: [], blocked: [], excluded: [], skipped: [] }; },
    decide_library_sync_revision: ({ revision: wanted, decision }) => { sync.pendingReview = []; return { revision: wanted, decision, decidedAt: ago(0) }; },
    list_change_requests: () => ({ requests }),
    approve_change_request: ({ id: wanted }) => Object.assign(requests.find((item) => item.id === wanted && item.status === "pending") ?? fail("申请已经处理过"), { status: "approved", decidedAt: ago(0) }),
    reject_change_request: ({ id: wanted }) => Object.assign(requests.find((item) => item.id === wanted), { status: "rejected", decidedAt: ago(0) }),
    list_library_sync_conflicts: () => ({ conflictCount: conflicts.length, conflicts }),
    resolve_library_sync_conflict: ({ id: wanted, resolution, decide }) => { take(conflicts, (item) => item.id === wanted); return { id: wanted, resolution, value: null, choice: decide }; },
    list_library_mcp_servers: () => mcp,
    list_mcp_installs: () => mcpInstalls.filter((item) => isShown(item.target)),
    fill_library_mcp_server: ({ name, secrets, localPaths }) => { const entry = mcp.find((item) => item.name === name); entry.missingSecrets = entry.missingSecrets.filter((field) => !secrets[field]); entry.missingLocalPaths = entry.missingLocalPaths.filter((field) => !localPaths[field]); Object.assign(entry.localPathValues, localPaths); entry.writable = !entry.missingSecrets.length && !entry.missingLocalPaths.length; return { name, filled: [], missingSecrets: entry.missingSecrets, missingLocalPaths: entry.missingLocalPaths, writable: entry.writable }; },
    remove_library_mcp_server: ({ name }) => { take(mcp, (item) => item.name === name); for (const install of mcpInstalls) if (install.server === name) install.inLibrary = false; },
    add_library_mcp_servers: ({ text }) => { let data; try { data = JSON.parse(text); } catch { fail("JSON 解析失败：第 1 行"); } const list = Object.keys(data.mcpServers ?? {}); list.forEach((name) => mcp.push(server(name, "stdio", { command: data.mcpServers[name].command, args: data.mcpServers[name].args ?? [] }))); return { imported: list, unchanged: [] }; },
    scan_mcp_import_candidates: () => ({ warnings: [], candidates: [
      { id: "linear", name: "linear", transport: "http", command: null, args: [], env: {}, url: "https://mcp.linear.app/mcp", headers: {}, secrets: [], localPaths: [], sources: [{ harnessId: "codex:1", harnessName: "Codex", configPath: configs.codex, target: "codex", disabled: false }], dropped: [], library: "absent" },
      { id: "postgres-2", name: "postgres", transport: "stdio", command: "uvx", args: ["postgres-mcp", "--access-mode=unrestricted"], env: {}, url: null, headers: {}, secrets: [], localPaths: [], dropped: ["cwd", "timeout"], sources: [{ harnessId: "trae:1", harnessName: "Trae", configPath: configs.trae, target: "trae", disabled: true }], library: "conflict" },
      { id: "sentry", name: "sentry", transport: "http", command: null, args: [], env: {}, url: "https://mcp.sentry.dev/mcp", headers: {}, secrets: [], localPaths: [], sources: [{ harnessId: "claudeCode:1", harnessName: "Claude Code", configPath: configs.claudeCode, target: "claudeCode", disabled: false }], dropped: [], library: "same" },
    ] }),
    import_mcp_servers: ({ selections }) => { const names = selections.map((item) => item.rename ?? item.id); names.forEach((name) => mcp.push(server(name, "http", { url: "https://mcp.example.invalid/mcp", origin: "scan" }))); return { imported: names, unchanged: [] }; },
    preview_mcp_distribution: mcpPreview,
    confirm_mcp_distribution: (args) => { const preview = mcpPreview(args); return execute(preview, check(preview, args), applyMcp); },
    preview_self_registration: selfPreview,
    confirm_self_registration: (args) => { const preview = selfPreview(args); return execute(preview, check(preview, args), applyMcp); },
    get_self_executable_path: () => "D:\\Apps\\SkillsManager.exe",
    list_maintenance_skills: () => ({ skills: MAINTENANCE.map(([name, description]) => ({ name, description, version: "1.0.0", content: `---\nname: ${name}\n---\n# ${description}\n\n每一步都先预览，再由用户确认。\n`, harnesses: listAgents().map((item) => { const status = targetOf(item) === "opencode" ? "unsupported" : state.maintenance[name][targetOf(item)] ?? "notInstalled"; return { target: targetOf(item), targetName: item.name, path: "", status, installedVersion: status === "upgradable" ? "0.9.0" : status === "notInstalled" ? null : "1.0.0", reason: status === "unsupported" ? "配置读取失败，暂不能安装" : null }; }) })) }),
    preview_maintenance_skills: maintenancePreview,
    confirm_maintenance_skills: (args) => { const preview = maintenancePreview(args); return execute(preview, check(preview, args), applyMaintenance); },
    get_ai_classify_config: () => ({ configured: true, endpoint: "https://api.example.com/v1", model: "classifier-small", hasApiKey: state.aiKey, reviewCount: reviews.length }),
    save_ai_classify_config: (args) => { state.aiInput = args; if (args.clearApiKey || args.clear) state.aiKey = false; return { ...handlers.get_ai_classify_config(), ...(args.clear && { configured: false, endpoint: null, model: null }) }; },
    list_ai_classify_reviews: () => ({ items: reviews }),
    approve_ai_classify_review: ({ skill }) => { const item = take(reviews, (entry) => entry.skill === skill); const list = [...item.suggestedCategories, ...item.proposedCategories]; list.filter((name) => !categories.includes(name)).forEach((name) => categories.push(name)); return handlers.set_library_skill_categories({ skill, categories: list }); },
    dismiss_ai_classify_review: ({ skill }) => { take(reviews, (item) => item.skill === skill); return {}; },
    run_ai_classify: ({ skills: list }) => ({ results: list.map((skill) => ({ skill, outcome: "classified", requests: 1 })) }),
    list_library_trash: () => ({ items: trash }),
    delete_library_item: ({ skill, variant: variantName, version }) => {
      const entry = skillBy(skill);
      if (!variantName) skills.splice(skills.indexOf(entry), 1);
      else if (!version) entry.variants = entry.variants.filter((item) => item.name !== variantName);
      else { const owner = entry.variants.find((item) => item.name === variantName); if (owner.recommended.version === version) fail("推荐版本不能删除"); owner.versions = owner.versions.filter((item) => item.version !== version); }
      trash.unshift({ id: `t-${skill}-${version ?? ""}`, kind: version ? "version" : variantName ? "variant" : "skill", skill, variant: variantName, version, deletedAt: ago(0), expiresAt: later(30), expired: false });
      return {};
    },
    restore_library_trash_item: ({ id: wanted }) => { const item = take(trash, (entry) => entry.id === wanted); return { id: wanted, kind: item.kind, restored: true, harnessImpact: [{ skill: "slide-maker", target: "claudeCode", targetName: "Claude Code", fromRevision: rev("a"), toRevision: rev("b") }] }; },
    preview_library_purge: () => ({ previewId: "purge-1", usage: { readable: true }, trash: trash.map((item) => ({ id: item.id, kind: item.kind, action: item.expired ? "purge" : "keep" })), history: { expiredEntries: 3 } }),
    confirm_library_purge: () => { const gone = trash.filter((item) => item.expired); gone.forEach((item) => trash.splice(trash.indexOf(item), 1)); return { previewId: "purge-1", usage: { readable: true }, trash: [], purged: gone.map((item) => item.id), removedHistoryEntries: 3, removedRemoteObjects: 0 }; },
    list_library_devices: () => ({ thisDevice: "this", devices: [{ deviceId: "this", label: "本机", thisDevice: true, retired: false, updatedAt: ago(2), revisions: ["a"] }, { deviceId: "3f9a21c4d0", label: "设备 3f9a21c4", thisDevice: false, retired: false, updatedAt: ago(1000), revisions: ["a", "b"] }] }),
    retire_library_device: () => ({}),
    list_library_state_history: ({ skill, mcp: name }) => ({ kind: skill ? "skill" : "mcpServer", name: skill ?? name, entries: skill ? [{ id: "s2", at: ago(2000), current: true, thisDevice: true, value: { categories: [{ name: "文档", locked: true }], variants: { general: { recommended: { version: "2.3.0" } } } } }, { id: "s1", at: ago(17_000), current: false, thisDevice: false, device: "3f9a21c4d0", value: { categories: [], variants: { general: { recommended: { version: "2.2.1" } } } } }] : [{ id: "m1", at: ago(900), current: true, thisDevice: true, value: { command: "npx", args: ["demo"] } }] }),
    restore_library_state: () => ({ kind: "skill", changed: true, harnessImpact: [] }),
    list_local_edits: () => localEdits,
    keep_local_edit: ({ skill, target }) => { localEdits.installs = []; return { status: "kept", skill, target, agentId: "", keptAt: ago(0) }; },
    save_local_edit: () => { localEdits.installs[0].savedDrafts.push(drafts[0].id); return { status: "saved", draft: drafts[0] }; },
    import_modified_revision: () => { localEdits.revisions[0].importedDrafts.push(drafts[0].id); return { status: "imported", draft: drafts[0] }; },
    preview_revision_restore: ({ revision: wanted }) => ({ ...localEdits.revisions[0], revision: wanted, executed: false, previewId: `rr-${state.edits}`, source: { kind: "remote" }, affected: [], backupRoot: `${U}AppData\\Local\\skill-sync-manager\\local-edits\\backups` }),
    confirm_revision_restore: ({ previewId }) => { if (previewId !== `rr-${state.edits}`) fail("预览编号已失效"); localEdits.revisions = []; general(skillBy("invoice-ocr")).versions[0].revisions[0].integrity = "ok"; return { executed: true, backup: { path: "D:\\backup\\1" } }; },
    check_app_update: () => ({ currentVersion: "0.6.0", latestVersion: "0.7.0", hasUpdate: true, releaseNotes: "## 0.7.0\n\n- 改进同步冲突的处理", assetSize: 9_800_000, canAutoInstall: true, message: null }),
    install_app_update: () => ({ version: "0.7.0", exePath: "", message: "SHA-256 校验通过，重启后生效" }),
    open_release_page: () => undefined,
    restart_app: () => { state.restarted = true; },
    "plugin:window|is_maximized": () => state.maximized ?? false,
    "plugin:window|toggle_maximize": () => { state.maximized = !state.maximized; },
    "plugin:window|minimize": () => undefined,
    "plugin:window|close": () => { state.closed = true; },
    "plugin:window|start_dragging": () => { state.dragged = true; },
    "plugin:dialog|open": () => `${U}Documents\\skills`,
  };

  if (options.empty) {
    for (const list of [skills, installs, disk, mcp, mcpInstalls, requests, conflicts, reviews, drafts, trash, sync.pendingReview, localEdits.installs, localEdits.revisions]) list.length = 0;
    for (const on of Object.values(state.maintenance)) for (const target of Object.keys(on)) delete on[target];
  }

  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  // 测试可以让某个命令变慢或失败。慢的是送回来的过程：内容仍是开始读那一刻的。
  const slow = {};
  const broken = {};
  /** 每个命令正在跑几次，最多同时跑过几次。 */
  const running = {};
  const peak = {};
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    transformCallback: (callback) => callback,
    invoke: async (command, args = {}) => {
      calls.push([command, clone(args)]);
      running[command] = (running[command] ?? 0) + 1;
      peak[command] = Math.max(peak[command] ?? 0, running[command]);
      try {
        await wait(3);
        if (!handlers[command]) { console.error(`合成后端没有实现 ${command}`); throw `没有实现 ${command}`; }
        if (broken[command]) throw broken[command];
        const result = clone(handlers[command](args));
        if (slow[command]) await wait(slow[command]);
        return result;
      } finally {
        running[command] -= 1;
      }
    },
  };
  window.__BACKEND__ = { hiddenIds, calls, state, installs, disk, mcpInstalls, links, requests, sync, slow, broken, running, peak };
})();
