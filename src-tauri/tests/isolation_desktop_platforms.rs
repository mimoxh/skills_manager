//! 工单 01：只有能保证 WebView 数据隔离的平台才允许以隔离模式启动桌面。
//!
//! macOS 的 WKWebView 不支持指定数据目录，框架只提供仍位于真实用户资料库下的数据存储，
//! 因此隔离模式下必须拒绝启动桌面；CLI 与 stdio MCP 没有 WebView，不受影响。

use skill_sync_manager_lib::isolation;

#[test]
fn desktop_isolation_is_refused_where_webview_data_cannot_be_confined() {
    isolation::desktop_isolation_support("windows")
        .expect("Windows 可把 WebView2 数据目录放进隔离根目录");

    let mac = isolation::desktop_isolation_support("macos").expect_err("macOS 必须拒绝");
    let text = mac.to_string();
    assert!(text.contains("隔离"), "{text}");
    assert!(
        text.contains("WKWebView"),
        "应说明 WKWebView 无法隔离：{text}"
    );
    assert!(
        text.contains("CLI"),
        "应提示 CLI 与 MCP 仍可隔离运行：{text}"
    );

    for os in ["linux", "freebsd"] {
        assert!(
            isolation::desktop_isolation_support(os).is_err(),
            "未验证的平台 {os} 应拒绝"
        );
    }
}
