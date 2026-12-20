//! 工单 01：在系统钥匙串边界放置记录型替身，证明隔离实例从不调用钥匙串。
//!
//! 替身在任何钥匙串调用之前安装，所有读写都落在进程内存中，不触碰真实钥匙串。
//! 先用应用自己的钥匙串存储确认替身确实拦截到调用，再验证隔离实例的行为。

use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use skill_sync_manager_lib::{
    isolation,
    models::SyncConfig,
    service::AppService,
    sync::secrets::{self, KeyringSecretStore, SecretStore},
};
use std::{
    any::Any,
    collections::HashMap,
    sync::{Arc, Mutex},
};

type Calls = Arc<Mutex<Vec<String>>>;
type Values = Arc<Mutex<HashMap<String, String>>>;

struct RecordingBuilder {
    calls: Calls,
    values: Values,
}

struct RecordingCredential {
    key: String,
    calls: Calls,
    values: Values,
}

impl CredentialBuilderApi for RecordingBuilder {
    fn build(
        &self,
        _target: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        let key = format!("{service}/{user}");
        self.calls.lock().unwrap().push(format!("build {key}"));
        Ok(Box::new(RecordingCredential {
            key,
            calls: Arc::clone(&self.calls),
            values: Arc::clone(&self.values),
        }))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CredentialApi for RecordingCredential {
    fn set_password(&self, password: &str) -> keyring::Result<()> {
        self.calls.lock().unwrap().push(format!("set {}", self.key));
        self.values
            .lock()
            .unwrap()
            .insert(self.key.clone(), password.to_string());
        Ok(())
    }

    fn get_password(&self) -> keyring::Result<String> {
        self.calls.lock().unwrap().push(format!("get {}", self.key));
        self.values
            .lock()
            .unwrap()
            .get(&self.key)
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn delete_password(&self) -> keyring::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("delete {}", self.key));
        self.values.lock().unwrap().remove(&self.key);
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[test]
fn isolated_instance_never_reaches_the_keychain_boundary() {
    let calls: Calls = Arc::default();
    keyring::set_default_credential_builder(Box::new(RecordingBuilder {
        calls: Arc::clone(&calls),
        values: Arc::default(),
    }));

    // 替身生效检查：应用的钥匙串存储必须被替身拦截。
    let probe = KeyringSecretStore::new("skill-sync-manager");
    probe.set("boundary-probe", "synthetic").unwrap();
    assert_eq!(
        probe.get("boundary-probe").unwrap().as_deref(),
        Some("synthetic")
    );
    assert!(
        !calls.lock().unwrap().is_empty(),
        "替身没有拦截到钥匙串调用"
    );
    calls.lock().unwrap().clear();

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    std::env::set_var(isolation::ISOLATION_ROOT_ENV, &root);
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    isolation::enter_from_env().unwrap();

    let service = AppService::new().unwrap();
    service
        .sync_set_config(
            SyncConfig::default(),
            Some("synthetic-secret".into()),
            Some("synthetic-pass".into()),
        )
        .unwrap();
    let stored = secrets::default_secret_store()
        .get(secrets::SECRET_ACCESS_KEY)
        .unwrap();
    service
        .sync_set_config(
            SyncConfig::default(),
            Some(String::new()),
            Some(String::new()),
        )
        .unwrap();

    assert_eq!(stored.as_deref(), Some("synthetic-secret"));
    assert_eq!(
        *calls.lock().unwrap(),
        Vec::<String>::new(),
        "隔离实例不得调用系统钥匙串"
    );
}
