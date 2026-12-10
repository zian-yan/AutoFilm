use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

use serde_json::Value;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
/// 小于该体积的响应不做 gzip，避免小包压缩的 CPU 抖动。
const GZIP_MIN_BYTES: usize = 2048;

#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub version: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub remote_addr: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn json_body(&self) -> Result<Value, String> {
        if self.body.is_empty() {
            return Err("请求体为空".to_string());
        }
        serde_json::from_slice(&self.body).map_err(|err| format!("请求体不是合法 JSON: {err}"))
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    /// 体积较大的静态资源可以在启动后压缩一次并复用，避免每个新会话都重压一遍。
    /// 命中 `Accept-Encoding: gzip` 时优先用它，而不是现算。
    precompressed: Option<&'static [u8]>,
}

impl Response {
    pub fn new(status: u16, content_type: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: content_type.into(),
            body: body.into(),
            headers: Vec::new(),
            precompressed: None,
        }
    }

    /// 挂上预压缩字节；仅当请求声明支持 gzip 且内容可压缩时才会被使用。
    pub fn with_precompressed(mut self, bytes: Option<&'static [u8]>) -> Self {
        self.precompressed = bytes;
        self
    }

    pub fn json(status: u16, value: &Value) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        Self::new(status, "application/json; charset=utf-8", body)
    }

    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self::new(status, "text/plain; charset=utf-8", body.into())
    }

    pub fn html(body: impl Into<Vec<u8>>) -> Self {
        Self::new(200, "text/html; charset=utf-8", body)
    }

    pub fn redirect(location: impl Into<String>) -> Self {
        Self::new(302, "text/plain; charset=utf-8", Vec::new()).with_header("Location", location)
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// 给响应打上 ETag，配合 [`Response::prepare`] 支持 `If-None-Match` → 304。
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        let etag = etag.into();
        if !etag.is_empty() {
            self.headers.push(("ETag".to_string(), etag));
        }
        self
    }

    fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn compressible(&self) -> bool {
        let content_type = self.content_type.to_ascii_lowercase();
        content_type.starts_with("application/json")
            || content_type.starts_with("application/javascript")
            || content_type.starts_with("text/")
            || content_type.starts_with("image/svg")
    }

    /// 按请求头协商：命中 `If-None-Match` 时降级为 304，可压缩内容按 `Accept-Encoding` 做 gzip。
    pub fn prepare(mut self, request: &Request) -> Self {
        if let Some(etag) = self.header_value("etag").map(str::to_string) {
            let matched = request
                .header("if-none-match")
                .is_some_and(|candidate| etag_matches(candidate, &etag));
            if matched {
                self.status = 304;
                self.content_type = String::new();
                self.body = Vec::new();
                return self;
            }
        }

        let accepts_gzip = request
            .header("accept-encoding")
            .is_some_and(|value| value.to_ascii_lowercase().contains("gzip"));
        if accepts_gzip && self.compressible() && self.body.len() >= GZIP_MIN_BYTES {
            let compressed = self
                .precompressed
                .map(|bytes| bytes.to_vec())
                .or_else(|| gzip_bytes(&self.body));
            if let Some(compressed) = compressed {
                self.body = compressed;
                self.headers
                    .push(("Content-Encoding".to_string(), "gzip".to_string()));
                self.headers
                    .push(("Vary".to_string(), "Accept-Encoding".to_string()));
            }
        }

        self
    }

    /// 写响应；`keep_alive = false` 时声明 `Connection: close`，由调用方决定是否继续读。
    pub fn write_to(&self, stream: &mut TcpStream, keep_alive: bool) -> io::Result<()> {
        let mut head = String::with_capacity(256);
        head.push_str("HTTP/1.1 ");
        head.push_str(&self.status.to_string());
        head.push(' ');
        head.push_str(status_text(self.status));
        head.push_str("\r\n");

        if !self.content_type.is_empty() {
            head.push_str("Content-Type: ");
            head.push_str(&self.content_type);
            head.push_str("\r\n");
        }
        head.push_str("Content-Length: ");
        head.push_str(&self.body.len().to_string());
        head.push_str(if keep_alive {
            "\r\nConnection: keep-alive\r\n"
        } else {
            "\r\nConnection: close\r\n"
        });
        if self.header_value("cache-control").is_none() {
            head.push_str("Cache-Control: no-store\r\n");
        }
        head.push_str("X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n");

        for (name, value) in &self.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");

        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

/// 一次读取的结果。把「请求不完整」的几种原因分开，才能返回 408 / 413 / 431 而不是
/// 直接断连——否则客户端只看到空响应，排障时会误判成网络故障。
#[derive(Debug)]
pub enum ReadOutcome {
    Request(Request),
    /// `header = true` 表示请求头超限（431），否则是请求体超限（413）。
    TooLarge {
        header: bool,
    },
    Timeout,
    /// 对端在完整请求到达前关闭连接。
    Closed,
}

/// 单连接内的读缓冲：keep-alive 与管道化请求都复用同一块，多读的字节留在缓冲里。
pub struct Reader {
    buffer: Vec<u8>,
    chunk: [u8; 2048],
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub fn new() -> Self {
        Self {
            buffer: Vec::with_capacity(2048),
            chunk: [0u8; 2048],
        }
    }
}

/// 从连接上读一个完整请求；`Reader` 里的剩余字节归下一个请求。
pub fn read_request(
    reader: &mut Reader,
    stream: &mut TcpStream,
    remote_addr: &str,
) -> io::Result<ReadOutcome> {
    let deadline = Instant::now() + REQUEST_DEADLINE;

    let header_end = loop {
        if let Some(position) = find_header_end(&reader.buffer) {
            break position;
        }
        if reader.buffer.len() > MAX_HEADER_BYTES {
            return Ok(ReadOutcome::TooLarge { header: true });
        }
        if Instant::now() >= deadline {
            return Ok(ReadOutcome::Timeout);
        }

        match stream.read(&mut reader.chunk) {
            Ok(0) => return Ok(ReadOutcome::Closed),
            Ok(read) => reader.buffer.extend_from_slice(&reader.chunk[..read]),
            Err(err) if is_timeout(&err) => return Ok(ReadOutcome::Timeout),
            Err(err) => return Err(err),
        }
    };

    let header_text = String::from_utf8_lossy(&reader.buffer[..header_end]).to_string();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let target = parts.next().unwrap_or("/").to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();
    if method.is_empty() {
        return Ok(ReadOutcome::Closed);
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            match headers.get_mut(&name) {
                // Cookie 是唯一允许重复出现且语义为「拼接」的头：先到的保留，后到的续上。
                Some(existing) if name == "cookie" => {
                    existing.push_str("; ");
                    existing.push_str(&value);
                }
                Some(existing) => {
                    existing.clear();
                    existing.push_str(&value);
                }
                None => {
                    headers.insert(name, value);
                }
            }
        }
    }

    let path = target.split(['?', '#']).next().unwrap_or("/").to_string();

    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY_BYTES {
        return Ok(ReadOutcome::TooLarge { header: false });
    }

    let body_start = header_end + 4;
    let body_end = body_start + content_length;
    while reader.buffer.len() < body_end {
        if Instant::now() >= deadline {
            return Ok(ReadOutcome::Timeout);
        }
        match stream.read(&mut reader.chunk) {
            Ok(0) => return Ok(ReadOutcome::Closed),
            Ok(read) => reader.buffer.extend_from_slice(&reader.chunk[..read]),
            Err(err) if is_timeout(&err) => return Ok(ReadOutcome::Timeout),
            Err(err) => return Err(err),
        }
    }

    let body = reader.buffer[body_start..body_end].to_vec();
    reader.buffer.drain(..body_end);

    Ok(ReadOutcome::Request(Request {
        method,
        path,
        version,
        headers,
        body,
        remote_addr: remote_addr.to_string(),
    }))
}

/// 判断「保持连接」：HTTP/1.1 默认长连，`Connection: close` 显式关闭。
pub fn wants_keep_alive(request: &Request) -> bool {
    match request.header("connection") {
        Some(value) => {
            let value = value.to_ascii_lowercase();
            !value.split(',').any(|part| part.trim() == "close")
                && !request.version.eq_ignore_ascii_case("HTTP/1.0")
        }
        None => !request.version.eq_ignore_ascii_case("HTTP/1.0"),
    }
}

fn is_timeout(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn etag_matches(candidate: &str, etag: &str) -> bool {
    let target = etag.trim().trim_start_matches("W/");
    candidate.split(',').any(|part| {
        let part = part.trim();
        part == "*" || part.trim_start_matches("W/") == target
    })
}

/// gzip 压缩；静态资源的预压缩也走这里，保证压缩级别只有一处定义。
pub(crate) fn gzip_bytes(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        207 => "Multi-Status",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        423 => "Locked",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(headers: &[(&str, &str)]) -> Request {
        Request {
            method: "GET".to_string(),
            path: "/assets/app.js".to_string(),
            version: "HTTP/1.1".to_string(),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: Vec::new(),
            remote_addr: "127.0.0.1".to_string(),
        }
    }

    #[test]
    fn matching_etag_turns_response_into_not_modified() {
        let response = Response::new(200, "text/css; charset=utf-8", "body".to_string())
            .with_etag("\"abc-4\"");

        let prepared = response.prepare(&request(&[("if-none-match", "\"abc-4\"")]));
        assert_eq!(prepared.status, 304);
        assert!(prepared.body.is_empty());
        assert_eq!(prepared.header_value("etag"), Some("\"abc-4\""));
        assert!(prepared.content_type.is_empty());
    }

    #[test]
    fn different_etag_keeps_full_response() {
        let response = Response::new(200, "text/css", "body".to_string()).with_etag("\"new\"");
        let prepared = response.prepare(&request(&[("if-none-match", "\"old\"")]));
        assert_eq!(prepared.status, 200);
        assert_eq!(prepared.body, b"body".to_vec());
    }

    #[test]
    fn gzip_only_when_negotiated_and_large_enough() {
        let body = "a".repeat(4096);

        let compressed = Response::new(200, "application/json; charset=utf-8", body.clone())
            .prepare(&request(&[("accept-encoding", "gzip, deflate")]));
        assert_eq!(compressed.header_value("content-encoding"), Some("gzip"));
        assert!(compressed.body.len() < body.len());

        let identity = Response::new(200, "application/json; charset=utf-8", body.clone())
            .prepare(&request(&[]));
        assert_eq!(identity.header_value("content-encoding"), None);
        assert_eq!(identity.body.len(), body.len());

        let small = Response::new(200, "application/json", "{}".to_string())
            .prepare(&request(&[("accept-encoding", "gzip")]));
        assert_eq!(small.header_value("content-encoding"), None);
    }

    #[test]
    fn precompressed_body_is_used_without_recompressing() {
        // 用明显不同于现压结果的字节，证明走的是预压缩分支。
        static PACKED: &[u8] = b"precompressed-payload";
        let body = "a".repeat(4096);

        let response = Response::new(200, "application/javascript", body.clone())
            .with_precompressed(Some(PACKED))
            .prepare(&request(&[("accept-encoding", "gzip")]));

        assert_eq!(response.header_value("content-encoding"), Some("gzip"));
        assert_eq!(response.body, PACKED.to_vec());

        // 客户端不支持 gzip 时仍返回原文。
        let identity = Response::new(200, "application/javascript", body.clone())
            .with_precompressed(Some(PACKED))
            .prepare(&request(&[]));
        assert_eq!(identity.header_value("content-encoding"), None);
        assert_eq!(identity.body.len(), body.len());
    }

    #[test]
    fn etag_matching_tolerates_weak_and_list_values() {
        assert!(etag_matches("W/\"a\"", "\"a\""));
        assert!(etag_matches("\"x\", \"a\"", "\"a\""));
        assert!(etag_matches("*", "\"a\""));
        assert!(!etag_matches("\"b\"", "\"a\""));
    }

    #[test]
    fn keep_alive_follows_version_and_connection_header() {
        assert!(wants_keep_alive(&request(&[])));
        assert!(!wants_keep_alive(&request(&[("connection", "close")])));
        assert!(wants_keep_alive(&request(&[("connection", "keep-alive")])));

        let mut http10 = request(&[]);
        http10.version = "HTTP/1.0".to_string();
        assert!(!wants_keep_alive(&http10), "HTTP/1.0 默认短连接");
    }

    fn connected_pair() -> (std::net::TcpStream, std::net::TcpStream) {
        use std::net::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = TcpStream::connect(addr).expect("connect");
        let (server, _) = listener.accept().expect("accept");
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read timeout");
        (client, server)
    }

    #[test]
    fn reads_pipelined_requests_and_keeps_leftovers_buffered() {
        use std::io::Write;

        let (mut client, mut server) = connected_pair();
        let first = "GET /api/state HTTP/1.1\r\nHost: x\r\nCookie: a=1\r\nCookie: b=2\r\n\r\n";
        let second = "POST /api/login HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}";
        client
            .write_all(format!("{first}{second}").as_bytes())
            .expect("write");
        client.flush().expect("flush");

        let mut reader = Reader::new();
        let ReadOutcome::Request(one) =
            read_request(&mut reader, &mut server, "127.0.0.1").expect("read first")
        else {
            panic!("首个请求应完整读出");
        };
        assert_eq!(one.method, "GET");
        assert_eq!(one.path, "/api/state");
        assert_eq!(one.header("cookie"), Some("a=1; b=2"), "重复 Cookie 应拼接");

        let ReadOutcome::Request(two) =
            read_request(&mut reader, &mut server, "127.0.0.1").expect("read second")
        else {
            panic!("管道化的第二个请求应留在缓冲里");
        };
        assert_eq!(two.method, "POST");
        assert_eq!(two.body, b"{}");
    }

    #[test]
    fn reports_oversized_header_and_body() {
        use std::io::Write;

        let (mut client, mut server) = connected_pair();
        let huge = format!(
            "GET / HTTP/1.1\r\nX-Pad: {}\r\n",
            "a".repeat(MAX_HEADER_BYTES + 64)
        );
        client.write_all(huge.as_bytes()).expect("write");
        client.flush().expect("flush");

        let mut reader = Reader::new();
        let outcome = read_request(&mut reader, &mut server, "127.0.0.1").expect("read");
        assert!(
            matches!(outcome, ReadOutcome::TooLarge { header: true }),
            "超长请求头应判定为 431"
        );

        let (mut client, mut server) = connected_pair();
        let body = format!(
            "POST /api/config HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        client.write_all(body.as_bytes()).expect("write");
        client.flush().expect("flush");

        let mut reader = Reader::new();
        let outcome = read_request(&mut reader, &mut server, "127.0.0.1").expect("read");
        assert!(
            matches!(outcome, ReadOutcome::TooLarge { header: false }),
            "超长请求体应判定为 413"
        );
    }
}
