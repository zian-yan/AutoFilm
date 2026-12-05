//! 存储浏览目录缓存：TTL + stale-while-revalidate + 单飞合并。
//!
//! 设计要点：
//! - 上游请求除「强制刷新」外一律带 `refresh = false`，优先命中 OpenList 自身的目录缓存；
//! - 命中缓存立即返回已序列化好的 JSON（零排序、零序列化），过期后先返回旧数据再后台刷新；
//! - 同一 key 的上游请求单飞，避免快速连点把上游打穿。

use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tracing::{debug, warn};

/// 新鲜期：命中直接返回，不触发任何上游请求。
pub const FRESH_TTL: Duration = Duration::from_secs(30);
/// 陈旧上限：超过则视为未命中（同步等待上游）。
pub const STALE_TTL: Duration = Duration::from_secs(300);
/// 缓存 key 上限，超出按最久未使用淘汰。
pub const MAX_KEYS: usize = 512;
/// 上游慢请求日志阈值。
const SLOW_UPSTREAM_MS: u64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowseMode {
    /// 文件 + 目录（存储浏览表格）
    All,
    /// 仅目录（配置编辑器里的目录选择器）
    DirsOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BrowseKey {
    pub alist: String,
    pub mode: BrowseMode,
    pub path: String,
}

impl BrowseKey {
    pub fn new(alist: impl Into<String>, mode: BrowseMode, path: impl Into<String>) -> Self {
        Self {
            alist: alist.into(),
            mode,
            path: path.into(),
        }
    }
}

/// 缓存中的单条目录项（两种 mode 共用同一结构，多出的字段对前端向后兼容）。
#[derive(Debug, Clone, Serialize)]
pub struct BrowseEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    /// 新鲜命中
    Hit,
    /// 陈旧命中（已触发后台刷新）
    Stale,
    /// 未命中，本次同步等待上游
    Miss,
}

impl CacheState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Stale => "stale",
            Self::Miss => "miss",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServedListing {
    /// 已序列化的 entries JSON 数组文本（`Arc` 共享，命中路径不重新序列化）
    pub entries_json: Arc<String>,
    pub entries_len: usize,
    pub state: CacheState,
    /// 缓存数据的年龄，单位毫秒
    pub age_ms: u64,
    /// 最近一次上游请求耗时，单位毫秒
    pub upstream_ms: u64,
    /// 最近一次上游请求是否带了 refresh=true（即是否强制上游重扫）
    pub upstream_refresh: bool,
}

impl ServedListing {
    pub fn is_forced_refresh(&self) -> bool {
        self.state == CacheState::Miss && self.upstream_refresh
    }
}

#[derive(Debug, Clone)]
struct CachedListing {
    entries_json: Arc<String>,
    entries_len: usize,
    fetched_at: Instant,
    /// LRU 计数：命中时用 `fetch_add` 更新，避免为了记一次访问去抢写锁。
    last_used: Arc<AtomicU64>,
    upstream_ms: u64,
    upstream_refresh: bool,
}

pub struct BrowseCache {
    fresh: Duration,
    stale: Duration,
    max_keys: usize,
    clock: AtomicU64,
    entries: RwLock<HashMap<BrowseKey, CachedListing>>,
    locks: Mutex<HashMap<BrowseKey, Arc<Mutex<()>>>>,
}

impl Default for BrowseCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowseCache {
    pub fn new() -> Self {
        Self::with_limits(FRESH_TTL, STALE_TTL, MAX_KEYS)
    }

    pub fn with_limits(fresh: Duration, stale: Duration, max_keys: usize) -> Self {
        Self {
            fresh,
            stale,
            max_keys: max_keys.max(1),
            clock: AtomicU64::new(0),
            entries: RwLock::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
        }
    }

    /// 丢弃全部缓存（配置热应用时调用）。
    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
    }

    /// 只失效某个 AList 客户端的缓存。
    pub fn invalidate_alist(&self, alist: &str) {
        let mut map = self.entries.write().unwrap_or_else(|err| err.into_inner());
        map.retain(|key, _| key.alist != alist);
    }

    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 命中缓存或同步等待上游。
    ///
    /// `refresh = true` 时跳过读缓存并强制上游重扫（仅「刷新目录」按钮使用）。
    pub async fn get_or_fetch<F, Fut>(
        self: &Arc<Self>,
        key: BrowseKey,
        refresh: bool,
        fetch: F,
    ) -> Result<ServedListing, String>
    where
        F: FnOnce(bool) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Vec<BrowseEntry>, String>> + Send + 'static,
    {
        let requested_at = Instant::now();

        if !refresh && let Some(entry) = self.touch(&key) {
            let age = entry.fetched_at.elapsed();
            if age < self.fresh {
                debug!(
                    alist = %key.alist,
                    path = %key.path,
                    state = "hit",
                    age_ms = age.as_millis() as u64,
                    "存储浏览缓存命中"
                );
                return Ok(served(entry, CacheState::Hit));
            }

            if age < self.stale {
                let cache = Arc::clone(self);
                let bg_key = key.clone();
                match tokio::runtime::Handle::try_current() {
                    Ok(handle) => {
                        handle.spawn(async move {
                            cache.revalidate(bg_key, fetch).await;
                        });
                    }
                    Err(_) => {
                        debug!(
                            alist = %key.alist,
                            path = %key.path,
                            "无异步运行时，跳过后台刷新，直接返回陈旧目录"
                        );
                    }
                }
                debug!(
                    alist = %key.alist,
                    path = %key.path,
                    state = "stale",
                    age_ms = age.as_millis() as u64,
                    "存储浏览缓存陈旧命中，已触发后台刷新"
                );
                return Ok(served(entry, CacheState::Stale));
            }
        }

        let _guard = self.lock_for(&key).await;

        if !refresh && let Some(entry) = self.peek(&key) {
            // 等待锁期间别的请求已刷新（或本请求发起之后才写入），直接复用，避免重复上游请求。
            if entry.fetched_at.elapsed() < self.fresh || entry.fetched_at >= requested_at {
                let entry = self.touch(&key).unwrap_or(entry);
                debug!(
                    alist = %key.alist,
                    path = %key.path,
                    state = "hit",
                    merged = true,
                    "存储浏览缓存命中（合并并发请求）"
                );
                return Ok(served(entry, CacheState::Hit));
            }
        }

        let started = Instant::now();
        let entries = fetch(refresh).await?;
        let upstream_ms = started.elapsed().as_millis() as u64;

        if upstream_ms >= SLOW_UPSTREAM_MS {
            warn!(
                alist = %key.alist,
                path = %key.path,
                upstream_ms,
                upstream_refresh = refresh,
                "AList 目录读取缓慢"
            );
        }

        let entry = self.store(key.clone(), entries, upstream_ms, refresh);
        debug!(
            alist = %key.alist,
            path = %key.path,
            state = "miss",
            upstream_ms,
            upstream_refresh = refresh,
            entries = entry.entries_len,
            "存储浏览缓存未命中，已写入缓存"
        );
        Ok(served(entry, CacheState::Miss))
    }

    async fn revalidate<F, Fut>(self: Arc<Self>, key: BrowseKey, fetch: F)
    where
        F: FnOnce(bool) -> Fut,
        Fut: Future<Output = Result<Vec<BrowseEntry>, String>>,
    {
        let _guard = self.lock_for(&key).await;

        if let Some(entry) = self.peek(&key)
            && entry.fetched_at.elapsed() < self.fresh
        {
            return;
        }

        let started = Instant::now();
        match fetch(false).await {
            Ok(entries) => {
                let upstream_ms = started.elapsed().as_millis() as u64;
                self.store(key.clone(), entries, upstream_ms, false);
                debug!(
                    alist = %key.alist,
                    path = %key.path,
                    upstream_ms,
                    "存储浏览缓存后台刷新完成"
                );
                if upstream_ms >= SLOW_UPSTREAM_MS {
                    warn!(
                        alist = %key.alist,
                        path = %key.path,
                        upstream_ms,
                        "AList 后台刷新目录缓慢"
                    );
                }
            }
            Err(err) => {
                warn!(
                    alist = %key.alist,
                    path = %key.path,
                    error = %err,
                    "存储浏览缓存后台刷新失败，继续使用旧数据"
                );
            }
        }
    }

    fn next_clock(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn peek(&self, key: &BrowseKey) -> Option<CachedListing> {
        self.entries
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .get(key)
            .cloned()
    }

    /// 命中路径：读锁 + 原子计数，向上翻目录时不再和写入方抢写锁。
    fn touch(&self, key: &BrowseKey) -> Option<CachedListing> {
        let clock = self.next_clock();
        let map = self.entries.read().unwrap_or_else(|err| err.into_inner());
        let entry = map.get(key)?;
        entry.last_used.store(clock, Ordering::Relaxed);
        Some(entry.clone())
    }

    fn store(
        &self,
        key: BrowseKey,
        mut entries: Vec<BrowseEntry>,
        upstream_ms: u64,
        upstream_refresh: bool,
    ) -> CachedListing {
        sort_entries(key.mode, &mut entries);
        let entries_len = entries.len();
        let entries_json =
            Arc::new(serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string()));

        let cached = CachedListing {
            entries_json,
            entries_len,
            fetched_at: Instant::now(),
            last_used: Arc::new(AtomicU64::new(self.next_clock())),
            upstream_ms,
            upstream_refresh,
        };

        let mut map = self.entries.write().unwrap_or_else(|err| err.into_inner());
        map.retain(|existing, value| existing == &key || value.fetched_at.elapsed() < self.stale);

        // 并发未命中会同时插入多条：必须循环淘汰到上限，只淘汰一条会让容量随并发
        // 数量一起膨胀（大目录的 entries_json 每份都是 MB 级）。
        while map.len() >= self.max_keys && !map.contains_key(&key) {
            let victim = map
                .iter()
                .min_by_key(|(_, value)| value.last_used.load(Ordering::Relaxed))
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else { break };
            map.remove(&victim);
        }

        map.insert(key, cached.clone());
        cached
    }

    async fn lock_for(&self, key: &BrowseKey) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut locks = self.locks.lock().await;
            if locks.len() > self.max_keys * 2 {
                locks.retain(|_, mutex| Arc::strong_count(mutex) > 1);
            }
            locks
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        mutex.lock_owned().await
    }
}

fn sort_entries(mode: BrowseMode, entries: &mut [BrowseEntry]) {
    match mode {
        // 排序键只算一次：几万条目的目录里，逐次比较都 `to_lowercase()` 会产生
        // O(n log n) 次临时 String 分配。
        BrowseMode::All => {
            entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
        }
        BrowseMode::DirsOnly => entries.sort_by(|left, right| left.name.cmp(&right.name)),
    }
}

fn served(entry: CachedListing, state: CacheState) -> ServedListing {
    ServedListing {
        age_ms: entry.fetched_at.elapsed().as_millis() as u64,
        entries_json: entry.entries_json,
        entries_len: entry.entries_len,
        state,
        upstream_ms: entry.upstream_ms,
        upstream_refresh: entry.upstream_refresh,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    fn entry(name: &str, is_dir: bool) -> BrowseEntry {
        BrowseEntry {
            name: name.to_string(),
            path: format!("/{name}"),
            is_dir,
            size: 0,
            modified: 0,
        }
    }

    fn key(path: &str) -> BrowseKey {
        BrowseKey::new("demo", BrowseMode::All, path)
    }

    #[tokio::test]
    async fn fresh_hit_does_not_call_upstream() {
        let cache = Arc::new(BrowseCache::new());
        let calls = Arc::new(AtomicUsize::new(0));

        let first = {
            let calls = Arc::clone(&calls);
            cache
                .get_or_fetch(key("/a"), false, move |_| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![entry("b", true), entry("a.txt", false)])
                })
                .await
                .unwrap()
        };
        assert_eq!(first.state, CacheState::Miss);
        assert_eq!(first.entries_len, 2);

        let second = {
            let calls = Arc::clone(&calls);
            cache
                .get_or_fetch(key("/a"), false, move |_| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![])
                })
                .await
                .unwrap()
        };
        assert_eq!(second.state, CacheState::Hit);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(second.entries_json.as_str(), first.entries_json.as_str());
    }

    #[tokio::test]
    async fn refresh_flag_bypasses_cache_and_upstream_sees_refresh() {
        let cache = Arc::new(BrowseCache::new());
        let seen = Arc::new(Mutex::new(Vec::new()));

        for refresh in [false, true, true] {
            let seen = Arc::clone(&seen);
            let served = cache
                .get_or_fetch(key("/a"), refresh, move |force| async move {
                    seen.lock().await.push(force);
                    Ok(vec![entry("b", true)])
                })
                .await
                .unwrap();
            if refresh {
                assert_eq!(served.state, CacheState::Miss);
                assert!(served.upstream_refresh);
            }
        }

        assert_eq!(*seen.lock().await, vec![false, true, true]);
    }

    #[tokio::test]
    async fn stale_serves_immediately_and_revalidates_in_background() {
        let cache = Arc::new(BrowseCache::with_limits(
            Duration::from_millis(20),
            Duration::from_secs(5),
            16,
        ));
        let calls = Arc::new(AtomicUsize::new(0));

        {
            let calls = Arc::clone(&calls);
            cache
                .get_or_fetch(key("/a"), false, move |_| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![entry("first", true)])
                })
                .await
                .unwrap();
        }

        tokio::time::sleep(Duration::from_millis(40)).await;

        let stale = {
            let calls = Arc::clone(&calls);
            cache
                .get_or_fetch(key("/a"), false, move |_| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![entry("second", true)])
                })
                .await
                .unwrap()
        };
        assert_eq!(stale.state, CacheState::Stale);
        assert!(stale.entries_json.contains("first"));

        // 后台刷新完成后，缓存内容已换成新数据
        tokio::time::sleep(Duration::from_millis(80)).await;
        let refreshed = cache
            .get_or_fetch(key("/a"), false, |_| async move {
                Ok(vec![entry("third", true)])
            })
            .await
            .unwrap();
        assert!(refreshed.entries_json.contains("second"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn concurrent_misses_share_one_upstream_call() {
        let cache = Arc::new(BrowseCache::with_limits(Duration::ZERO, Duration::ZERO, 16));
        let calls = Arc::new(AtomicUsize::new(0));

        let make = |calls: Arc<AtomicUsize>| {
            let cache = Arc::clone(&cache);
            async move {
                cache
                    .get_or_fetch(key("/slow"), false, move |_| async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        Ok(vec![entry("dir", true)])
                    })
                    .await
            }
        };

        let (left, right) = tokio::join!(make(Arc::clone(&calls)), make(Arc::clone(&calls)));
        assert!(left.is_ok());
        assert!(right.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn never_exceeds_max_keys_under_burst() {
        let cache = Arc::new(BrowseCache::with_limits(FRESH_TTL, STALE_TTL, 4));

        for index in 0..20 {
            let path = format!("/burst-{index}");
            cache
                .get_or_fetch(key(&path), false, |_| async move { Ok(vec![]) })
                .await
                .unwrap();
            assert!(
                cache.len() <= 4,
                "第 {index} 次插入后缓存条目 {} 超过上限",
                cache.len()
            );
        }
    }

    #[tokio::test]
    async fn evicts_least_recently_used_when_full() {
        let cache = Arc::new(BrowseCache::with_limits(FRESH_TTL, STALE_TTL, 2));

        for path in ["/a", "/b", "/c"] {
            cache
                .get_or_fetch(key(path), false, move |_| async move { Ok(vec![]) })
                .await
                .unwrap();
        }

        assert_eq!(cache.len(), 2);
    }

    #[tokio::test]
    async fn invalidate_alist_only_drops_that_client() {
        let cache = Arc::new(BrowseCache::new());
        cache
            .get_or_fetch(key("/a"), false, |_| async move { Ok(vec![]) })
            .await
            .unwrap();
        cache
            .get_or_fetch(
                BrowseKey::new("other", BrowseMode::All, "/a"),
                false,
                |_| async move { Ok(vec![]) },
            )
            .await
            .unwrap();

        cache.invalidate_alist("demo");
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn all_mode_sorts_directories_first() {
        let mut entries = vec![
            entry("b.txt", false),
            entry("Z-dir", true),
            entry("a-dir", true),
        ];
        sort_entries(BrowseMode::All, &mut entries);
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["a-dir", "Z-dir", "b.txt"]);
    }
}
