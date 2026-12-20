//! 验收测试：自更新只接受与下载内容一致的 sha256 摘要（规格见 .scratch/mcp-confirm-digest/spec.md）。
//! 实现时不要为了变绿修改或删除本文件；认为测试写错请回报。

use super::verify_digest;
use sha2::{Digest, Sha256};

const ZIP: &[u8] = b"portable zip bytes";

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn matching_sha256_digest_passes() {
    assert!(verify_digest(ZIP, Some(&format!("sha256:{}", hex(ZIP)))).is_ok());
}

#[test]
fn mismatched_sha256_digest_is_rejected() {
    assert!(verify_digest(ZIP, Some(&format!("sha256:{}", hex(b"other")))).is_err());
}

#[test]
fn missing_digest_is_rejected_with_sha256_in_message() {
    let err = verify_digest(ZIP, None).expect_err("missing digest must not pass").to_string();
    assert!(err.contains("SHA-256"), "{err}");
}

#[test]
fn unrecognized_digest_formats_are_rejected() {
    for digest in [String::new(), hex(ZIP), format!("md5:{}", hex(ZIP)), format!("sha512:{}", hex(ZIP))] {
        assert!(verify_digest(ZIP, Some(&digest)).is_err(), "{digest:?} passed");
    }
}
