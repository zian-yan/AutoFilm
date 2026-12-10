use std::{
    io::{self, Read},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::net::{TcpListener as AsyncListener, TcpStream as AsyncStream};
use tracing::{error, info, warn};

use crate::admin::{AdminContext, http, router};

const MAX_CONNECTIONS: usize = 32;
/// 单连接最多处理多少个请求，防止 keep-alive 被无限复用。
const MAX_KEEP_ALIVE_REQUESTS: usize = 100;
/// 首请求读取上限；与 `http::REQUEST_DEADLINE` 对齐，避免读超时先于死线触发。
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// 长事务（MediaWarp 重启 + 健康检查）最多等 45 秒，写超时必须更大。
const WRITE_TIMEOUT: Duration = Duration::from_secs(70);
/// keep-alive 空闲等待：比首请求短，避免闲连接长期占住 blocking 线程。
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);
/// accept 持续报错时的退避，避免把 CPU 打满。
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(200);

pub struct WebHandle {
    pub listen: String,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl WebHandle {
    /// 停止 accept 循环。
    ///
    /// 这里**不等待**端口释放：面板换监听地址时，新 listener 已经在
    /// `apply_web` 里先绑定好了（同地址只会走 Keep 分支，不会重启），
    /// 因此没有「先关旧再绑同一个端口」的时序问题。同步等待反而会在
    /// 单核容器上把唯一的 async worker 卡住（实测多出 2 秒）。
    pub fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for WebHandle {
    fn drop(&mut self) {
        self.stop();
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

    // accept 循环改成 async 任务：不再用 5ms 轮询 std listener，也不会因为
    // accept 线程被阻塞而拖慢新连接。连接处理仍是阻塞实现，放到 blocking 池执行。
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| "Web 管理面板需要在 Tokio 运行时内启动".to_string())?;

    let task = handle.spawn(accept_loop(listener, addr, ctx));

    Ok(WebHandle {
        listen,
        task: Some(task),
    })
}

/// 连接计数守卫：无论处理函数正常返回还是 panic，都会把名额还回去。
struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn accept_loop(listener: TcpListener, addr: SocketAddr, ctx: Arc<AdminContext>) {
    let listener = match AsyncListener::from_std(listener) {
        Ok(listener) => listener,
        Err(err) => {
            error!(error = %err, "Web 面板监听句柄转异步失败");
            return;
        }
    };

    let active = Arc::new(AtomicUsize::new(0));
    info!(listen = %addr, "Web 管理面板开始监听");

    // 退出由 `WebHandle::stop` 的 abort 完成：abort 会 drop 掉这个 future，
    // listener 随之关闭。这里不额外维护关闭信号，避免 stop 阻塞 runtime。
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                if !try_reserve(&active) {
                    // 打满时不能在 accept 循环里同步写 503：慢客户端会把
                    // 后续连接一起堵住。
                    reject_busy(stream);
                    continue;
                }
                let guard = ActiveGuard(active.clone());
                spawn_connection(stream, peer, ctx.clone(), guard);
            }
            Err(err) => {
                warn!(error = %err, "Web 面板接受连接失败");
                tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
            }
        }
    }
}

/// 连接处理是同步实现（基于 std TcpStream 的读超时与 keep-alive），
/// 放进 blocking 池执行，不会占用 async worker。
fn spawn_connection(
    stream: AsyncStream,
    peer: SocketAddr,
    ctx: Arc<AdminContext>,
    guard: ActiveGuard,
) {
    let stream = match stream.into_std() {
        Ok(stream) => stream,
        Err(err) => {
            warn!(peer = %peer, error = %err, "Web 连接转为阻塞句柄失败");
            return;
        }
    };

    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        if let Err(err) = handle_connection(stream, peer, &ctx) {
            warn!(peer = %peer, error = %err, "Web 请求处理失败");
        }
    });
}

fn reject_busy(stream: AsyncStream) {
    let Ok(mut stream) = stream.into_std() else {
        return;
    };
    tokio::task::spawn_blocking(move || {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        // 先把已到达的请求读掉：带着未读数据关闭连接会触发 RST，
        // 客户端会看到「连接被重置」而不是 503，等于「服务繁忙」这层提示失效。
        let mut scratch = [0u8; 4096];
        let mut drained = 0usize;
        while drained < 16 * 1024 {
            match stream.read(&mut scratch) {
                Ok(0) | Err(_) => break,
                Ok(read) => drained += read,
            }
        }
        let _ = http::Response::text(503, "服务繁忙，请稍后重试").write_to(&mut stream, false);
        // 半关闭写端并短暂等对端读完，进一步避免 RST 把响应吞掉。
        let _ = stream.shutdown(std::net::Shutdown::Write);
        std::thread::sleep(Duration::from_millis(20));
    });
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
