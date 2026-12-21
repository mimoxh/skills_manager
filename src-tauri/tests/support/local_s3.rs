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
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
    time::Duration,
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

/// 网关对 If-None-Match 的处理方式。
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Conditions {
    Honour,
    /// 当作没看见，照样覆盖并返回成功。
    Ignore,
    /// 以 501 拒绝带条件的写入。
    Reject,
}

pub struct LocalS3 {
    pub endpoint: String,
    root: PathBuf,
    credentials: Vec<(String, String)>,
    deny_all: HashSet<String>,
    read_only: Arc<Mutex<HashSet<String>>>,
    delay_ms: Arc<AtomicU64>,
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    holds: Holds,
    conditions: Arc<AtomicU8>,
    shutdown: Arc<AtomicBool>,
    address: std::net::SocketAddr,
    join: Option<JoinHandle<()>>,
}

type RequestFilter = Box<dyn Fn(&RecordedRequest) -> bool + Send + Sync>;
type RequestsReached = Box<dyn Fn(&[RecordedRequest]) -> bool + Send + Sync>;
type Holds = Arc<Mutex<Vec<Arc<Hold>>>>;

/// 受控并发：命中 `when` 的请求停在处理之前，直到已收到的请求满足 `until` 或等待超时。
struct Hold {
    when: RequestFilter,
    until: RequestsReached,
    patience: Duration,
}

struct RecordingAccess {
    holds: Holds,
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    deny_all: HashSet<String>,
    read_only: Arc<Mutex<HashSet<String>>>,
    delay_ms: Arc<AtomicU64>,
}

impl RecordingAccess {
    fn record_and_decide(&self, cx: &S3AccessContext<'_>) -> (RecordedRequest, S3Result<()>) {
        let delay = self.delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let (bucket, key) = match cx.s3_path().as_object() {
            Some((bucket, key)) => (Some(bucket.to_string()), Some(key.to_string())),
            None => (cx.s3_path().get_bucket_name().map(str::to_string), None),
        };
        let access_key = cx.credentials().map(|value| value.access_key.clone());
        let op = cx.s3_op().name().to_string();
        let request = RecordedRequest {
            op: op.clone(),
            bucket: bucket.clone(),
            key,
            query: cx.uri().query().unwrap_or_default().to_string(),
            access_key: access_key.clone(),
        };
        self.records
            .lock()
            .expect("request recorder poisoned")
            .push(request.clone());
        (request, self.decide(access_key, bucket, &op))
    }

    async fn wait_for_holds(&self, request: &RecordedRequest) {
        let matching: Vec<Arc<Hold>> = self
            .holds
            .lock()
            .expect("holds poisoned")
            .iter()
            .filter(|hold| (hold.when)(request))
            .cloned()
            .collect();
        for hold in matching {
            let deadline = std::time::Instant::now() + hold.patience;
            while std::time::Instant::now() < deadline
                && !(hold.until)(&self.records.lock().expect("request recorder poisoned"))
            {
                // 服务只有一个线程，等待必须让出，否则其他请求进不来。
                let _ = tokio::task::spawn_blocking(|| {
                    std::thread::sleep(Duration::from_millis(5));
                })
                .await;
            }
        }
    }

    fn decide(&self, access_key: Option<String>, bucket: Option<String>, op: &str) -> S3Result<()> {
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
            let read_only = self.read_only.lock().expect("read-only policy poisoned");
            if read_only.contains(&bucket) && matches!(op, "PutObject" | "DeleteObject") {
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
        Box::pin(async move {
            let (request, decision) = self.record_and_decide(cx);
            self.wait_for_holds(&request).await;
            decision
        })
    }
}

struct ServerConfig {
    root: PathBuf,
    credentials: Vec<(String, String)>,
    deny_all: HashSet<String>,
    read_only: Arc<Mutex<HashSet<String>>>,
    delay_ms: Arc<AtomicU64>,
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    holds: Holds,
    conditions: Arc<AtomicU8>,
    shutdown: Arc<AtomicBool>,
}

fn spawn_server(
    config: ServerConfig,
    bind: SocketAddr,
    retry_bind: bool,
    ready_tx: mpsc::Sender<Result<SocketAddr, String>>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("创建本地 S3 runtime 失败");
        runtime.block_on(async move {
            let mut attempts = if retry_bind { 40 } else { 1 };
            let listener = loop {
                match tokio::net::TcpListener::bind(bind).await {
                    Ok(listener) => break listener,
                    Err(error) => {
                        attempts -= 1;
                        if attempts == 0 {
                            let _ = ready_tx.send(Err(format!("绑定本地 S3 失败：{error}")));
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            };
            let address = listener.local_addr().expect("读取本地 S3 地址失败");
            let fs = match s3s_fs::FileSystem::new(&config.root) {
                Ok(fs) => fs,
                Err(error) => {
                    let _ = ready_tx.send(Err(format!("创建 S3 文件系统失败：{error:?}")));
                    return;
                }
            };
            let mut auth = SimpleAuth::new();
            for (access, secret) in &config.credentials {
                auth.register(access.clone(), secret.clone().into());
            }
            let access = RecordingAccess {
                holds: config.holds,
                records: config.records,
                deny_all: config.deny_all,
                read_only: config.read_only,
                delay_ms: config.delay_ms,
            };
            let mut builder = S3ServiceBuilder::new(fs);
            builder.set_auth(auth);
            builder.set_access(access);
            let service = builder.build();
            let _ = ready_tx.send(Ok(address));

            loop {
                if config.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let Ok((socket, _)) = listener.accept().await else {
                    continue;
                };
                if config.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let io = hyper_util::rt::TokioIo::new(socket);
                let service = service.clone();
                let conditions = Arc::clone(&config.conditions);
                let service = hyper::service::service_fn(move |mut request: hyper::Request<_>| {
                    let mode = conditions.load(Ordering::SeqCst);
                    let reject = mode == Conditions::Reject as u8
                        && request.headers().contains_key("if-none-match");
                    if mode == Conditions::Ignore as u8 {
                        request.headers_mut().remove("if-none-match");
                    }
                    let call = hyper::service::Service::call(&service, request);
                    async move {
                        if reject {
                            let body = s3s::Body::from("NotImplemented".to_string());
                            let mut response = hyper::Response::new(body);
                            *response.status_mut() = hyper::StatusCode::NOT_IMPLEMENTED;
                            return Ok(response);
                        }
                        call.await
                    }
                });
                tokio::spawn(async move {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, service)
                        .await;
                });
            }
        });
    })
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
        let read_only = Arc::new(Mutex::new(
            policy.read_only.iter().cloned().collect::<HashSet<_>>(),
        ));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let holds = Arc::new(Mutex::new(Vec::new()));
        let conditions = Arc::new(AtomicU8::new(Conditions::Honour as u8));
        let credentials: Vec<(String, String)> = credentials
            .iter()
            .map(|(access, secret)| ((*access).to_string(), (*secret).to_string()))
            .collect();
        let deny_all: HashSet<String> = policy.deny_all.iter().cloned().collect();

        let (ready_tx, ready_rx) = mpsc::channel();
        let config = ServerConfig {
            root: root.to_path_buf(),
            credentials: credentials.clone(),
            deny_all: deny_all.clone(),
            read_only: Arc::clone(&read_only),
            delay_ms: Arc::clone(&delay_ms),
            records: Arc::clone(&records),
            holds: Arc::clone(&holds),
            conditions: Arc::clone(&conditions),
            shutdown: Arc::clone(&shutdown),
        };
        let join = spawn_server(
            config,
            "127.0.0.1:0".parse().expect("回环绑定地址应合法"),
            false,
            ready_tx,
        );

        let address = ready_rx
            .recv()
            .expect("本地 S3 启动线程异常退出")
            .unwrap_or_else(|error| panic!("{error}"));
        LocalS3 {
            endpoint: format!("http://{address}"),
            root: root.to_path_buf(),
            credentials,
            deny_all,
            read_only,
            delay_ms,
            records,
            holds,
            conditions,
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

    /// 关停服务线程并关闭监听：新连接被拒绝，模拟断网。
    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    /// 在同一地址重新启动服务（根目录、凭据、记录与策略不变）。
    pub fn resume(&mut self) {
        if self.join.is_some() {
            return;
        }
        self.shutdown.store(false, Ordering::SeqCst);
        let (ready_tx, ready_rx) = mpsc::channel();
        let config = ServerConfig {
            root: self.root.clone(),
            credentials: self.credentials.clone(),
            deny_all: self.deny_all.clone(),
            read_only: Arc::clone(&self.read_only),
            delay_ms: Arc::clone(&self.delay_ms),
            records: Arc::clone(&self.records),
            holds: Arc::clone(&self.holds),
            conditions: Arc::clone(&self.conditions),
            shutdown: Arc::clone(&self.shutdown),
        };
        let join = spawn_server(config, self.address, true, ready_tx);
        match ready_rx.recv() {
            Ok(Ok(_)) => {
                self.join = Some(join);
            }
            Ok(Err(error)) => panic!("{error}"),
            Err(_) => panic!("本地 S3 恢复线程异常退出"),
        }
    }

    /// 让命中 `when` 的请求等到 `until` 成立（或超时）再处理，用来固定多台设备的先后顺序。
    pub fn hold(
        &self,
        when: impl Fn(&RecordedRequest) -> bool + Send + Sync + 'static,
        until: impl Fn(&[RecordedRequest]) -> bool + Send + Sync + 'static,
        patience: Duration,
    ) {
        self.holds
            .lock()
            .expect("holds poisoned")
            .push(Arc::new(Hold {
                when: Box::new(when),
                until: Box::new(until),
                patience,
            }));
    }

    pub fn clear_holds(&self) {
        self.holds.lock().expect("holds poisoned").clear();
    }

    pub fn set_conditions(&self, conditions: Conditions) {
        self.conditions.store(conditions as u8, Ordering::SeqCst);
    }

    /// 设置每个请求的额外延迟（毫秒），模拟慢网络。
    pub fn set_delay_ms(&self, ms: u64) {
        self.delay_ms.store(ms, Ordering::SeqCst);
    }

    /// 运行时切换某个桶的只读策略。
    pub fn set_read_only(&self, bucket: &str, on: bool) {
        let mut read_only = self.read_only.lock().expect("read-only policy poisoned");
        if on {
            read_only.insert(bucket.to_string());
        } else {
            read_only.remove(bucket);
        }
    }
}

impl Drop for LocalS3 {
    fn drop(&mut self) {
        self.stop();
    }
}
