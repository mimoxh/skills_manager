//! 测试进程内的本地 OpenAI 兼容 Chat Completions 服务：只绑定 127.0.0.1。
#![allow(dead_code)]

use serde_json::json;
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::Instant,
};

#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub at: Instant,
}

#[derive(Clone, Debug)]
pub struct Scripted {
    pub status: u16,
    pub body: String,
}

pub struct LocalOpenAi {
    endpoint: String,
    records: Arc<Mutex<Vec<RecordedRequest>>>,
    scripted: Arc<Mutex<VecDeque<Scripted>>>,
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn read_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) => return None,
            Ok(_) => {
                head.push(byte[0]);
                if head.len() > 64 * 1024 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let length = header_value(&headers, "content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).ok()?;
    Some(RecordedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
        at: Instant::now(),
    })
}

fn write_response(stream: &mut TcpStream, scripted: &Scripted) {
    let reason = match scripted.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        408 => "Request Timeout",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        scripted.status,
        reason,
        scripted.body.len(),
        scripted.body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

impl LocalOpenAi {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地 OpenAI 测试服务失败");
        let address = listener.local_addr().expect("读取本地 OpenAI 地址失败");
        let records = Arc::new(Mutex::new(Vec::new()));
        let scripted = Arc::new(Mutex::new(VecDeque::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_records = Arc::clone(&records);
        let thread_scripted = Arc::clone(&scripted);
        let thread_shutdown = Arc::clone(&shutdown);
        let join = std::thread::spawn(move || {
            while !thread_shutdown.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    continue;
                };
                let records = Arc::clone(&thread_records);
                let scripted = Arc::clone(&thread_scripted);
                std::thread::spawn(move || {
                    let Some(request) = read_request(&mut stream) else {
                        return;
                    };
                    records.lock().expect("OpenAI 请求记录锁损坏").push(request);
                    let response = scripted
                        .lock()
                        .expect("OpenAI 脚本锁损坏")
                        .pop_front()
                        .unwrap_or(Scripted {
                            status: 500,
                            body: "{\"error\":{\"message\":\"no scripted response\"}}".to_string(),
                        });
                    write_response(&mut stream, &response);
                });
            }
        });
        Self {
            endpoint: format!("http://{address}/v1"),
            records,
            scripted,
            shutdown,
            join: Some(join),
        }
    }

    pub fn endpoint(&self) -> String {
        self.endpoint.clone()
    }

    pub fn push(&self, scripted: Scripted) {
        self.scripted
            .lock()
            .expect("OpenAI 脚本锁损坏")
            .push_back(scripted);
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.records.lock().expect("OpenAI 请求记录锁损坏").clone()
    }
}

impl Drop for LocalOpenAi {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Ok(stream) = TcpStream::connect(
            self.endpoint
                .trim_start_matches("http://")
                .trim_end_matches("/v1"),
        ) {
            drop(stream);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub fn chat_completion(content: &str) -> Scripted {
    Scripted {
        status: 200,
        body: json!({
            "id": "chatcmpl-sm18",
            "object": "chat.completion",
            "created": 0,
            "model": "fake-model",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }]
        })
        .to_string(),
    }
}

pub fn classify_reply(categories: &[&str], new: &[&str], confidence: f64) -> Scripted {
    chat_completion(
        &json!({
            "categories": categories,
            "newCategories": new,
            "confidence": confidence
        })
        .to_string(),
    )
}
