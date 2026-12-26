//! 一个 MCP 条目在某个工具的配置文件里怎么写。每种写法只列出和常见写法不同的地方。

use crate::mcp_refs::RefStyle;

#[derive(Clone, Copy)]
pub struct Dialect {
    pub name: &'static str,
    pub body: Body,
    /// 工具会不会展开环境变量引用、认哪种写法。
    pub refs: RefSupport,
    pub sse: Sse,
    /// 配置文件的扩展名，用来核对用户自己填的路径。
    pub extensions: &'static [&'static str],
}

#[derive(Clone, Copy)]
pub enum Body {
    Json(JsonShape),
    Codex,
    /// Cordis 补丁里的插件行。
    Dsh,
    Hermes,
}

#[derive(Clone, Copy)]
pub struct JsonShape {
    /// 条目所在的对象：`mcpServers`、`mcp`、`mcp.servers`。
    pub section: &'static [&'static str],
    pub kind: Option<Kind>,
    /// command 和 args 写成一个数组。
    pub joined: bool,
    pub env: &'static str,
    pub url: &'static str,
    pub url_alias: Option<&'static str>,
    /// 请求头的键；不支持时给出原因。
    pub headers: Result<&'static str, &'static str>,
    /// 新建条目时空的也写出来的键。
    pub always: &'static [&'static str],
    /// 新建条目时附带的键；更新时不动。
    pub on_create: &'static [(&'static str, bool)],
    /// 停用写在哪个键、写成什么。
    pub disabled: Option<(&'static str, bool)>,
}

/// 写明传输方式的键；某种传输不写这个键时为 None。
#[derive(Clone, Copy)]
pub struct Kind {
    pub key: &'static str,
    pub stdio: Option<&'static str>,
    pub http: Option<&'static str>,
    pub sse: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct RefSupport {
    pub headers: RefStyle,
    pub env: RefStyle,
    /// command、args、url
    pub launch: RefStyle,
}

#[derive(Clone, Copy)]
pub enum Sse {
    /// 不支持；写入前拦住，附原因。
    No(&'static str),
    /// 和 HTTP 同样写法，读回来分不出来。
    Same,
    Marked,
}

const fn all(style: RefStyle) -> RefSupport {
    RefSupport {
        headers: style,
        env: style,
        launch: style,
    }
}

const fn kind(
    key: &'static str,
    stdio: Option<&'static str>,
    http: Option<&'static str>,
    sse: Option<&'static str>,
) -> Option<Kind> {
    Some(Kind {
        key,
        stdio,
        http,
        sse,
    })
}

/// 常见写法：`mcpServers` 下面 command、args、env 或 url、headers，不展开引用。
const COMMON: JsonShape = JsonShape {
    section: &["mcpServers"],
    kind: None,
    joined: false,
    env: "env",
    url: "url",
    url_alias: None,
    headers: Ok("headers"),
    always: &[],
    on_create: &[],
    disabled: None,
};
const PLAIN: Dialect = Dialect {
    name: "",
    body: Body::Json(COMMON),
    refs: all(RefStyle::None),
    sse: Sse::Marked,
    extensions: &["json"],
};
const DISABLED: Option<(&str, bool)> = Some(("disabled", true));

const CLAUDE_SHAPE: JsonShape = JsonShape {
    kind: kind("type", Some("stdio"), Some("http"), Some("sse")),
    always: &["args", "env"],
    ..COMMON
};
pub static CLAUDE: Dialect = Dialect {
    name: "claude",
    body: Body::Json(CLAUDE_SHAPE),
    refs: all(RefStyle::DollarDefault),
    ..PLAIN
};
/// 自定义 Harness 的 generic 格式：写法和 Claude Code 一样，但不知道会不会展开引用。
pub static GENERIC: Dialect = Dialect {
    name: "claude",
    body: Body::Json(CLAUDE_SHAPE),
    ..PLAIN
};

pub static TRAE: Dialect = Dialect {
    name: "trae",
    body: Body::Json(JsonShape {
        always: &["args"],
        disabled: DISABLED,
        ..COMMON
    }),
    sse: Sse::Same,
    ..PLAIN
};

const OPENCODE_SHAPE: JsonShape = JsonShape {
    section: &["mcp"],
    kind: kind("type", Some("local"), Some("remote"), Some("remote")),
    joined: true,
    env: "environment",
    on_create: &[("enabled", true)],
    disabled: Some(("enabled", false)),
    ..COMMON
};
pub static OPENCODE: Dialect = Dialect {
    name: "opencode",
    body: Body::Json(OPENCODE_SHAPE),
    refs: all(RefStyle::Brace),
    sse: Sse::Same,
    extensions: &["json", "jsonc"],
};
/// OpenCode 2.x 的结构；文件里已经有 `mcp.servers` 时用它，见 [`effective`]。
pub static OPENCODE_V2: Dialect = Dialect {
    name: "opencode",
    body: Body::Json(JsonShape {
        section: &["mcp", "servers"],
        on_create: &[],
        disabled: DISABLED,
        ..OPENCODE_SHAPE
    }),
    refs: all(RefStyle::Brace),
    sse: Sse::No("OpenCode 2.x 只支持 Streamable HTTP，不能写入 SSE 服务"),
    extensions: &["json", "jsonc"],
};
pub static MIMOCODE: Dialect = Dialect {
    name: "mimocode",
    body: Body::Json(OPENCODE_SHAPE),
    refs: all(RefStyle::Brace),
    sse: Sse::Same,
    extensions: &["json", "jsonc"],
};

pub static CODEX: Dialect = Dialect {
    name: "codex",
    body: Body::Codex,
    refs: RefSupport {
        launch: RefStyle::None,
        ..all(RefStyle::Named)
    },
    sse: Sse::No("Codex 只支持 stdio 与 streamable HTTP，不能写入 SSE 服务"),
    extensions: &["toml"],
};

pub static CURSOR: Dialect = Dialect {
    name: "cursor",
    body: Body::Json(JsonShape {
        kind: kind("type", Some("stdio"), None, None),
        ..COMMON
    }),
    refs: all(RefStyle::DollarEnv),
    sse: Sse::Same,
    ..PLAIN
};

pub static ANTIGRAVITY: Dialect = Dialect {
    name: "antigravity",
    body: Body::Json(JsonShape {
        url: "serverUrl",
        url_alias: Some("url"),
        disabled: DISABLED,
        ..COMMON
    }),
    sse: Sse::No("Antigravity 只支持 Streamable HTTP，不能写入 SSE 服务"),
    ..PLAIN
};

pub static DEVIN: Dialect = Dialect {
    name: "devin",
    body: Body::Json(JsonShape {
        kind: kind("transport", Some("stdio"), Some("http"), Some("sse")),
        disabled: DISABLED,
        ..COMMON
    }),
    refs: RefSupport {
        headers: RefStyle::Dollar,
        ..all(RefStyle::None)
    },
    ..PLAIN
};

pub static ALMA: Dialect = Dialect {
    name: "alma",
    body: Body::Json(JsonShape {
        kind: kind("transport", None, None, Some("sse")),
        ..COMMON
    }),
    ..PLAIN
};

pub static QODER_IDE: Dialect = Dialect {
    name: "qoder-ide",
    body: Body::Json(JsonShape {
        kind: kind("type", None, None, Some("sse")),
        headers: Err("Qoder IDE 的文档没有说明请求头写法，带请求头的服务先不写入"),
        ..COMMON
    }),
    ..PLAIN
};

pub static QODER_CLI: Dialect = Dialect {
    name: "qoder-cli",
    body: Body::Json(JsonShape {
        kind: kind("type", Some("stdio"), Some("http"), Some("sse")),
        disabled: DISABLED,
        ..COMMON
    }),
    refs: all(RefStyle::Dollar),
    ..PLAIN
};

pub static KIRO: Dialect = Dialect {
    name: "kiro",
    body: Body::Json(JsonShape {
        disabled: DISABLED,
        ..COMMON
    }),
    refs: RefSupport {
        launch: RefStyle::None,
        ..all(RefStyle::Dollar)
    },
    sse: Sse::No("Kiro 的文档没有说明支持 SSE，先不写入"),
    ..PLAIN
};

pub static DSH: Dialect = Dialect {
    name: "dsh",
    body: Body::Dsh,
    extensions: &["yml", "yaml"],
    ..PLAIN
};

pub static HERMES: Dialect = Dialect {
    name: "hermes",
    body: Body::Hermes,
    refs: all(RefStyle::Dollar),
    extensions: &["yaml", "yml"],
    ..PLAIN
};

static ALL: [&Dialect; 14] = [
    &CLAUDE,
    &TRAE,
    &OPENCODE,
    &MIMOCODE,
    &CODEX,
    &CURSOR,
    &ANTIGRAVITY,
    &DEVIN,
    &ALMA,
    &QODER_IDE,
    &QODER_CLI,
    &KIRO,
    &DSH,
    &HERMES,
];

/// 按写入记录和预览里的格式名查。
pub fn named(name: &str) -> Option<&'static Dialect> {
    ALL.into_iter().find(|dialect| dialect.name == name)
}

/// 自定义 Harness 可以选的格式。
pub const CUSTOM_FORMATS: [&str; 5] = ["generic", "claude", "codex", "opencode", "trae"];

pub fn custom(format: &str) -> Option<&'static Dialect> {
    match format {
        "generic" => Some(&GENERIC),
        format if CUSTOM_FORMATS.contains(&format) => named(format),
        _ => None,
    }
}

/// OpenCode 跟着文件里已有的结构写；其他写法不变。
pub fn effective(dialect: &'static Dialect, text: &str) -> &'static Dialect {
    let new_structure = || {
        let root = crate::json_edit::parse(text).unwrap_or_default();
        root["mcp"]["servers"].is_object()
    };
    if dialect.name == OPENCODE.name && new_structure() {
        &OPENCODE_V2
    } else {
        dialect
    }
}
