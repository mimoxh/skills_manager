//! 测试进程内的本地 S3 兼容服务：只绑定 127.0.0.1，数据只落在测试临时目录。

#![allow(dead_code)]

use s3s::{
    access::{S3Access, S3AccessContext},
    auth::SimpleAuth,
    service::S3ServiceBuilder,
    S3Result,
};
use std::{
    collections::HashSet,
    future::Future,
    net::TcpStream,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
};

#[derive(Clone, Debug, Default)]
pub struct Policy {
    pub deny_all: Vec<String>,
    pub read_only: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedRequest {
    pub op: String,
    pub bucket: Option<String>,
    pub key: Option<String>,
    pub query: String,
    pub access_key: Option<String>,
}

pub struct LocalS3 {
    pub endpoint: String,
    root: PathBuf,
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown: Arc<AtomicBool>,
    address: std::net::SocketAddr,
    join: Option<JoinHandle<()>>,
}

struct RecordingAccess {
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    deny_all: HashSet<String>,
    read_only: HashSet<String>,
}

impl RecordingAccess {
    fn record_and_decide(&self, cx: &S3AccessContext<'_>) -> S3Result<()> {
        let (bucket, key) = match cx.s3_path().as_object() {
            Some((bucket, key)) => (Some(bucket.to_string()), Some(key.to_string())),
            None => (cx.s3_path().get_bucket_name().map(str::to_string), None),
        };
        let access_key = cx.credentials().map(|value| value.access_key.clone());
        let op = cx.s3_op().name().to_string();
        self.records
            .lock()
            .expect("request recorder poisoned")
            .push(RecordedRequest {
                op: op.clone(),
                bucket: bucket.clone(),
                key,
                query: cx.uri().query().unwrap_or_default().to_string(),
                access_key: access_key.clone(),
            });

        if access_key.is_none() {
            return Err(s3s::s3_error!(AccessDenied, "Signature is required"));
        }
        if let Some(bucket) = bucket {
            if self.deny_all.contains(&bucket) {
                return Err(s3s::s3_error!(
                    AccessDenied,
                    "Bucket access denied by test policy"
                ));
            }
            if self.read_only.contains(&bucket)
                && matches!(op.as_str(), "PutObject" | "DeleteObject")
            {
                return Err(s3s::s3_error!(
                    AccessDenied,
                    "Bucket is read-only by test policy"
                ));
            }
        }
        Ok(())
    }
}

impl S3Access for RecordingAccess {
    fn check<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        cx: &'life1 mut S3AccessContext<'life2>,
    ) -> Pin<Box<dyn Future<Output = S3Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.record_and_decide(cx) })
    }
}

impl LocalS3 {
    pub fn start(
        root: &Path,
        buckets: &[&str],
        credentials: &[(&str, &str)],
        policy: Policy,
    ) -> LocalS3 {
        std::fs::create_dir_all(root).expect("创建 S3 根目录失败");
        for bucket in buckets {
            std::fs::create_dir_all(root.join(bucket)).expect("创建桶目录失败");
        }

        let records = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_root = root.to_path_buf();
        let thread_records = Arc::clone(&records);
        let thread_shutdown = Arc::clone(&shutdown);
        let credentials: Vec<(String, String)> = credentials
            .iter()
            .map(|(access, secret)| ((*access).to_string(), (*secret).to_string()))
            .collect();

        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("创建本地 S3 runtime 失败");
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = ready_tx.send(Err(format!("绑定本地 S3 失败：{error}")));
                        return;
                    }
                };
                let address = listener.local_addr().expect("读取本地 S3 地址失败");
                let fs = match s3s_fs::FileSystem::new(&thread_root) {
                    Ok(fs) => fs,
                    Err(error) => {
                        let _ = ready_tx.send(Err(format!("创建 S3 文件系统失败：{error:?}")));
                        return;
                    }
                };
                let mut auth = SimpleAuth::new();
                for (access, secret) in credentials {
                    auth.register(access, secret.into());
                }
                let access = RecordingAccess {
                    records: thread_records,
                    deny_all: policy.deny_all.iter().cloned().collect(),
                    read_only: policy.read_only.iter().cloned().collect(),
                };
                let mut builder = S3ServiceBuilder::new(fs);
                builder.set_auth(auth);
                builder.set_access(access);
                let service = builder.build();
                let _ = ready_tx.send(Ok(address));

                loop {
                    if thread_shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok((socket, _)) = listener.accept().await else {
                        continue;
                    };
                    if thread_shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    let io = hyper_util::rt::TokioIo::new(socket);
                    let service = service.clone();
                    tokio::spawn(async move {
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(io, service)
                            .await;
                    });
                }
            });
        });

        let address = ready_rx
            .recv()
            .expect("本地 S3 启动线程异常退出")
            .unwrap_or_else(|error| panic!("{error}"));
        LocalS3 {
            endpoint: format!("http://{address}"),
            root: root.to_path_buf(),
            records,
            shutdown,
            address,
            join: Some(join),
        }
    }

    pub fn bucket_dir(&self, bucket: &str) -> PathBuf {
        self.root.join(bucket)
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.records
            .lock()
            .expect("request recorder poisoned")
            .clone()
    }
}

impl Drop for LocalS3 {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
