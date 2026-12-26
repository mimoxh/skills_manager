//! 一个 MCP 条目在某个工具的配置文件里怎么写。

use crate::mcp_refs::RefStyle;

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

pub struct Dialect {
    pub name: &'static str,
    pub body: Body,
    pub refs: RefSupport,
    pub sse: Sse,
}

#[derive(Clone, Copy)]
pub enum Body {
    Json(JsonShape),
    Codex,
}

#[derive(Clone, Copy)]
pub struct JsonShape {
    /// ["mcpServers"]、["mcp"]、["mcp","servers"]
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

// ── 共享形状：每种方言只写与形状不同的部分 ──

const CLAUDE_SHAPE: JsonShape = JsonShape {
    section: &["mcpServers"],
    kind: Some(Kind {
        key: "type",
        stdio: Some("stdio"),
        http: Some("http"),
        sse: Some("sse"),
    }),
    joined: false,
    env: "env",
    url: "url",
    url_alias: None,
    headers: Ok("headers"),
    always: &["args", "env"],
    on_create: &[],
    disabled: None,
};

const TRAE_SHAPE: JsonShape = JsonShape {
    kind: None,
    always: &["args"],
    disabled: Some(("disabled", true)),
    ..CLAUDE_SHAPE
};

const OPENCODE_SHAPE: JsonShape = JsonShape {
    section: &["mcp"],
    kind: Some(Kind {
        key: "type",
        stdio: Some("local"),
        http: Some("remote"),
        sse: Some("remote"),
    }),
    joined: true,
    env: "environment",
    url: "url",
    url_alias: None,
    headers: Ok("headers"),
    always: &[],
    on_create: &[("enabled", true)],
    disabled: Some(("enabled", false)),
};

const DOLLAR_DEFAULT_REFS: RefSupport = RefSupport {
    headers: RefStyle::DollarDefault,
    env: RefStyle::DollarDefault,
    launch: RefStyle::DollarDefault,
};

const NO_REFS: RefSupport = RefSupport {
    headers: RefStyle::None,
    env: RefStyle::None,
    launch: RefStyle::None,
};

const BRACE_REFS: RefSupport = RefSupport {
    headers: RefStyle::Brace,
    env: RefStyle::Brace,
    launch: RefStyle::Brace,
};

pub static CLAUDE: Dialect = Dialect {
    name: "claude",
    body: Body::Json(CLAUDE_SHAPE),
    refs: DOLLAR_DEFAULT_REFS,
    sse: Sse::Marked,
};

/// 自定义 Harness 的 generic 格式：形状和 claude 一样，不展开引用。
pub static GENERIC: Dialect = Dialect {
    refs: NO_REFS,
    ..CLAUDE
};

pub static TRAE: Dialect = Dialect {
    name: "trae",
    body: Body::Json(TRAE_SHAPE),
    refs: NO_REFS,
    sse: Sse::Same,
};

pub static OPENCODE: Dialect = Dialect {
    name: "opencode",
    body: Body::Json(OPENCODE_SHAPE),
    refs: BRACE_REFS,
    sse: Sse::Same,
};

/// OpenCode 2.x：条目在 mcp.servers 下；不是按名字选的，由 effective() 判定。
pub static OPENCODE_V2: Dialect = Dialect {
    body: Body::Json(JsonShape {
        section: &["mcp", "servers"],
        on_create: &[],
        disabled: Some(("disabled", true)),
        ..OPENCODE_SHAPE
    }),
    sse: Sse::No("OpenCode 2.x 只支持 Streamable HTTP，不能写入 SSE 服务"),
    ..OPENCODE
};

pub static CODEX: Dialect = Dialect {
    name: "codex",
    body: Body::Codex,
    refs: RefSupport {
        headers: RefStyle::Named,
        env: RefStyle::Named,
        launch: RefStyle::None,
    },
    sse: Sse::No("Codex 只支持 stdio 与 streamable HTTP，不能写入 SSE 服务"),
};

pub fn named(name: &str) -> Option<&'static Dialect> {
    match name {
        "claude" => Some(&CLAUDE),
        "trae" => Some(&TRAE),
        "opencode" => Some(&OPENCODE),
        "codex" => Some(&CODEX),
        _ => None,
    }
}

/// OPENCODE 的文本里 mcp.servers 是对象时用 V2；其余原样。
pub fn effective(dialect: &'static Dialect, text: &str) -> &'static Dialect {
    if std::ptr::eq(dialect, &OPENCODE) {
        let is_v2 = crate::json_edit::parse(text)
            .ok()
            .and_then(|root| {
                root.get("mcp")?
                    .get("servers")
                    .map(|servers| servers.is_object())
            })
            .unwrap_or(false);
        if is_v2 {
            return &OPENCODE_V2;
        }
    }
    dialect
}
