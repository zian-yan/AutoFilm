use std::{
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use tracing::{error, info, warn};

use crate::admin::{AdminContext, http, router};

const MAX_CONNECTIONS: usize = 32;
const ACCEPT_INTERVAL: Duration = Duration::from_millis(5);
/// 单连接最多处理多少个请求，防止 keep-alive 被无限复用。
const MAX_KEEP_ALIVE_REQUESTS: usize = 100;
/// 首请求读取上限；与 `http::REQUEST_DEADLINE` 对齐，避免读超时先于死线触发。
const READ_TIMEOUT: Duration = std::time::Duration::from_secs(20);
/// 长事务（MediaWarp 重启 + 健康检查）最多等 45 秒，写超时必须更大。
const WRITE_TIMEOUT: Duration = Duration::from_secs(70);
/// keep-alive 空闲等待：比首请求短，避免闲连接长期占住工作线程。
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct WebHandle {
    pub listen: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WebHandle {
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start(ctx: Arc<AdminContext>) -> Result<WebHandle, String> {
    let web = ctx.web_config();
    let listener = bind(&web.listen, ctx.auth().enabled())?;
    serve(ctx, listener, web.listen)
}

pub fn bind(listen: &str, auth_enabled: bool) -> Result<TcpListener, String> {
    let addr: SocketAddr = listen
        .parse()
        .map_err(|_| format!("Web 面板监听地址无效: {listen}（需为 ip:port）"))?;

    if !auth_enabled && !addr.ip().is_loopback() {
        return Err(format!(
            "Web 面板监听 {addr} 但未设置访问密码，已拒绝启动；请设置 web.password，或改为回环地址（例如 127.0.0.1:8080）"
        ));
    }

    let listener =
        TcpListener::bind(addr).map_err(|err| format!("Web 面板监听 {addr} 失败: {err}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("设置 Web 面板非阻塞监听失败: {err}"))?;
    Ok(listener)
}

pub fn serve(
    ctx: Arc<AdminContext>,
    listener: TcpListener,
    listen: String,
) -> Result<WebHandle, String> {
    let addr = listener
        .local_addr()
        .map_err(|err| format!("读取 Web 面板监听地址失败: {err}"))?;

    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread = std::thread::Builder::new()
        .name("autofilm-web".to_string())
        .spawn(move || accept_loop(listener, addr, ctx, thread_stop))
        .map_err(|err| format!("启动 Web 面板线程失败: {err}"))?;

    Ok(WebHandle {
        listen,
        stop,
        thread: Some(thread),
    })
}

fn accept_loop(
    listener: TcpListener,
    addr: SocketAddr,
    ctx: Arc<AdminContext>,
    stop: Arc<AtomicBool>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    info!(listen = %addr, "Web 管理面板开始监听");

    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                if !try_reserve(&active) {
                    // 打满时不能在 accept 线程里同步写 503：慢客户端会把整个 accept
                    // 循环卡住，连「拒绝」都发不出去。
                    std::thread::spawn(move || {
                        let mut stream = stream;
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let _ = http::Response::text(503, "服务繁忙，请稍后重试")
                            .write_to(&mut stream, false);
                    });
                    continue;
                }

                let ctx = ctx.clone();
                let counter = active.clone();
                let spawned = std::thread::Builder::new()
                    .name("autofilm-web-conn".to_string())
                    .spawn(move || {
                        if let Err(err) = handle_connection(stream, peer, &ctx) {
                            warn!(peer = %peer, error = %err, "Web 请求处理失败");
                        }
                        counter.fetch_sub(1, Ordering::AcqRel);
                    });

                if let Err(err) = spawned {
                    active.fetch_sub(1, Ordering::AcqRel);
                    error!(error = %err, "创建 Web 连接处理线程失败");
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(ACCEPT_INTERVAL);
            }
            Err(err) => {
                warn!(error = %err, "Web 面板接受连接失败");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    info!("Web 管理面板已停止监听");
}

fn try_reserve(active: &AtomicUsize) -> bool {
    let mut current = active.load(Ordering::Acquire);
    loop {
        if current >= MAX_CONNECTIONS {
            return false;
        }
        match active.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    ctx: &AdminContext,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;

    let remote = peer.ip().to_string();
    let mut reader = http::Reader::new();
    let mut served = 0;

    loop {
        let outcome = http::read_request(&mut reader, &mut stream, &remote)?;
        let request = match outcome {
            http::ReadOutcome::Request(request) => request,
            http::ReadOutcome::TooLarge { header } => {
                let (status, message) = if header {
                    (431, "请求头过大")
                } else {
                    (413, "请求体超过上限")
                };
                let _ = http::Response::text(status, message).write_to(&mut stream, false);
                return Ok(());
            }
            http::ReadOutcome::Timeout => {
                let _ = http::Response::text(408, "请求超时").write_to(&mut stream, false);
                return Ok(());
            }
            http::ReadOutcome::Closed => return Ok(()),
        };

        let mut response = router::dispatch(ctx, &request);
        if ctx.auth().https() {
            response = response.with_header("Strict-Transport-Security", "max-age=15552000");
        }

        served += 1;
        let keep_alive = http::wants_keep_alive(&request) && served < MAX_KEEP_ALIVE_REQUESTS;
        response
            .prepare(&request)
            .write_to(&mut stream, keep_alive)?;
        if !keep_alive {
            return Ok(());
        }

        stream.set_read_timeout(Some(IDLE_TIMEOUT))?;
    }
}
