use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use alist::{
    Client,
    models::fs::{FsListReq, ObjLabelResp, ObjResp},
};
use chrono::{DateTime, Utc};
use filetime::FileTime;
use futures_util::stream::StreamExt;
use regex::Regex;
use reqwest::StatusCode;
use tokio::{fs, io::AsyncWriteExt, sync::Semaphore};
use tracing::{debug, info, warn};

use crate::{
    alist2strm::{
        config::{Config, GlobalConfig, SmartProtectionConfig, normalize_ext},
        errors::{Error, Result},
        path::{self, bdmv_root, download_url, is_bdmv_file, join_alist_path, suffix_of},
        protection::ProtectionManager,
        retry::RetryDirs,
        summary::{RunStats, RunSummary},
        utils::{collect_local_files, companion_file_is_stale, remove_empty_parents},
    },
    extensions::{IMAGE_EXTS, ISO_EXT, NFO_EXTS, SUBTITLE_EXTS},
};

const MAX_ATTACHMENT_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct Alist2Strm {
    config: Config,
    settings: GlobalConfig,
    strm_exts: HashSet<String>,
    client: Arc<Client>,
    server_url: String,
}

#[derive(Debug)]
struct ScannedFile {
    full_path: String,
    object: ObjResp,
    iso_bases: Arc<HashSet<String>>,
}

impl ScannedFile {
    fn plain(full_path: String, object: ObjResp) -> Self {
        Self {
            full_path,
            object,
            iso_bases: Arc::new(HashSet::new()),
        }
    }
}

#[derive(Debug)]
struct RunContext {
    client: Arc<Client>,
    http: reqwest::Client,
    server_url: String,
    base_path: String,
    download_semaphore: Arc<Semaphore>,
    download_exts: HashSet<String>,
    process_exts: HashSet<String>,
    sync_ignore_pattern: Option<Regex>,
    stats: Arc<RunStats>,
    force_strm: bool,
    ignore_dir_time: bool,
    retry_dirs: Arc<RetryDirs>,
    failed_dirs: Mutex<HashSet<String>>,
    created_dirs: Mutex<HashSet<PathBuf>>,
}

impl RunContext {
    async fn ensure_dir(&self, dir: &Path) -> Result<()> {
        {
            let created = self
                .created_dirs
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if created.contains(dir) {
                return Ok(());
            }
        }

        fs::create_dir_all(dir).await?;
        self.created_dirs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(dir.to_path_buf());
        Ok(())
    }

    fn note_failed_dir(&self, dir: &str) {
        let mut failed = self
            .failed_dirs
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        failed.insert(dir.to_string());
    }

    fn failed_dir_snapshot(&self) -> HashSet<String> {
        self.failed_dirs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathDecision {
    Process,
    Bdmv,
    Skip,
}

impl Alist2Strm {
    pub fn new(
        config: Config,
        settings: GlobalConfig,
        client: Arc<Client>,
        server_url: String,
    ) -> Self {
        let strm_exts = settings.strm_exts();
        Self {
            config,
            settings,
            strm_exts,
            client,
            server_url,
        }
    }

    pub async fn run(&self) -> Result<RunSummary> {
        self.run_from(&self.config.source_dir.clone(), false).await
    }

    pub async fn run_dir(&self, dir: &str) -> Result<RunSummary> {
        let root = normalize_remote_dir(dir);
        if !remote_is_under(&root, &self.config.source_dir) {
            return Err(Error::UnsafeRemotePath { path: root });
        }
        self.run_from(&root, true).await
    }

    async fn run_from(&self, scan_root: &str, subtree: bool) -> Result<RunSummary> {
        let Some(_output_slot) =
            crate::output_lock::output_lock().try_acquire_dirs([self.config.target_dir.clone()])
        else {
            return Err(Error::OutputBusy);
        };
        let stats = Arc::new(RunStats::new());
        self.log_start();
        if subtree {
            info!("子树局部运行根目录: {scan_root}（强制重写 .strm）");
        }

        let retry = if subtree {
            Arc::new(RetryDirs::empty())
        } else {
            Arc::new(RetryDirs::load(&self.config.target_dir, &self.config.id).await)
        };
        if !retry.is_empty() {
            info!(
                "上次任务有 {} 个目录未完成，本轮强制重扫，不受目录时间检查影响",
                retry.len()
            );
        }
        let context = Arc::new(
            self.create_context(stats.clone(), retry.clone(), subtree, subtree)
                .await?,
        );
        if subtree {
            info!(">>> 开始生成（子树局部）");
        } else {
            info!(">>> 开始生成");
        }
        let mut processed_local_paths = HashSet::new();
        let mut bdmv_collections: HashMap<String, Vec<(String, ObjResp)>> = HashMap::new();
        let mut unscanned_dirs: Vec<String> = Vec::new();
        let mut time_skipped_dirs: Vec<String> = Vec::new();
        let mut dir_times: Vec<(PathBuf, DateTime<Utc>)> = Vec::new();

        let mut incomplete_dirs: Vec<String> = Vec::new();
        self.collect_and_process_paths(
            context.clone(),
            scan_root,
            &mut processed_local_paths,
            &mut bdmv_collections,
            &mut unscanned_dirs,
            &mut time_skipped_dirs,
            &mut incomplete_dirs,
            &mut dir_times,
        )
        .await?;

        if self.config.dir_time_check && !subtree {
            info!(
                "目录时间检查：跳过 {} 个未变化的目录",
                time_skipped_dirs.len()
            );
        }

        let bdmv_paths = self.finalize_bdmv_paths(bdmv_collections);
        context
            .stats
            .bdmv_selected_count
            .store(bdmv_paths.len(), Ordering::Relaxed);
        if !bdmv_paths.is_empty() {
            info!(">>> 开始处理 BDMV 主片，共 {} 个", bdmv_paths.len());
        }
        for (full_path, object) in &bdmv_paths {
            let local_path = self.local_path(full_path, &object.name, &HashSet::new());
            processed_local_paths.insert(local_path);
        }
        self.process_paths(
            context.clone(),
            bdmv_paths
                .into_iter()
                .map(|(full_path, object)| ScannedFile::plain(full_path, object))
                .collect(),
        )
        .await?;

        if self.sync_enabled() {
            info!(">>> 开始清理");
            if subtree {
                self.cleanup_subtree(
                    &context,
                    scan_root,
                    processed_local_paths,
                    &unscanned_dirs,
                    &time_skipped_dirs,
                    &incomplete_dirs,
                )
                .await?;
            } else {
                self.cleanup_after_scan(
                    &context,
                    processed_local_paths,
                    &unscanned_dirs,
                    &time_skipped_dirs,
                    &incomplete_dirs,
                )
                .await?;
            }
        }

        if !subtree {
            self.apply_dir_times(dir_times).await;

            let mut failed_dirs = context.failed_dir_snapshot();
            failed_dirs.extend(unscanned_dirs.iter().cloned());
            failed_dirs.extend(incomplete_dirs.iter().cloned());
            if let Err(err) = retry.replace(&failed_dirs).await {
                warn!("写入待重扫记录失败: {err}");
            }
            if failed_dirs.is_empty() {
                if !retry.is_empty() {
                    info!("待重扫目录已全部处理成功，记录已清除");
                }
            } else {
                info!(
                    "本轮有 {} 个目录未完成（扫描失败或文件失败），已记录待下次重扫",
                    failed_dirs.len()
                );
            }
        }

        let summary = stats.summarize(&self.config);
        self.log_summary(&summary);
        Ok(summary)
    }

    fn log_start(&self) {
        info!("{}", "=".repeat(50));
        info!("开始任务: {}", self.config.id);
        info!("任务类型: 生成 STRM");
        info!("远端路径: {}", self.config.source_dir);
        info!("保存目录: {}", self.config.target_dir.display());
        info!(
            "平铺模式: {}",
            if self.config.flatten_mode {
                "开启"
            } else {
                "关闭"
            }
        );
        info!(
            "覆盖写入: {}",
            if self.config.overwrite {
                "开启"
            } else {
                "关闭"
            }
        );
        info!(
            "目录时间检查: {}",
            if self.config.dir_time_check {
                "开启"
            } else {
                "关闭"
            }
        );
        info!(
            "同步清理: {}",
            if self.sync_enabled() {
                "开启"
            } else {
                "关闭"
            }
        );
        info!("并发数: {}", self.settings.concurrency.max(1));
        let mut exts: Vec<&str> = self.strm_exts.iter().map(String::as_str).collect();
        exts.sort_unstable();
        info!(
            "生成后缀: {}（{}）",
            exts.join(" "),
            if self.settings.has_custom_strm_ext() {
                "自定义"
            } else {
                "默认"
            }
        );
        info!("{}", "=".repeat(50));
    }

    fn log_summary(&self, summary: &RunSummary) {
        info!(
            "【生成文件完成】 生成 {} 个，更新 {} 个，跳过 {} 个，跳过目录 {} 个，扫描失败目录 {} 个，文件失败 {} 个",
            summary.strm_created_count,
            summary.strm_updated_count,
            summary.strm_skipped_count + summary.attachment_skipped_count,
            summary.skipped_dir_count,
            summary.failed_dir_count,
            summary.failed_path_count
        );
        if self.sync_enabled() {
            info!(
                "【清理文件完成】 删除 {} 个，忽略 {} 个",
                summary.local_deleted_count, summary.local_delete_ignored_count
            );
        }
        info!("任务完成，用时 {}", format_duration(summary.duration));
    }

    async fn cleanup_after_scan(
        &self,
        context: &RunContext,
        processed_local_paths: HashSet<PathBuf>,
        unscanned_dirs: &[String],
        time_skipped_dirs: &[String],
        incomplete_dirs: &[String],
    ) -> Result<()> {
        let incomplete = [unscanned_dirs, time_skipped_dirs, incomplete_dirs].concat();
        let mut excluded_prefixes = Vec::new();
        let mut excluded_files = Vec::new();

        if !incomplete.is_empty() {
            if self.config.flatten_mode {
                warn!(
                    protected_dir_count = incomplete.len(),
                    "存在未完整扫描的目录且启用了平铺模式，本轮跳过本地清理以避免误删"
                );
                return Ok(());
            }

            excluded_prefixes = incomplete
                .iter()
                .filter_map(|dir| {
                    path::local_dir(
                        &self.config.source_dir,
                        &self.config.target_dir,
                        dir,
                        self.config.flatten_mode,
                    )
                })
                .collect();
            warn!(
                protected_dir_count = incomplete.len(),
                excluded_prefix_count = excluded_prefixes.len(),
                "存在失败、跳过或分页不完整的目录，已排除对应本地子树后执行清理"
            );
            self.exclude_bdmv_outputs(&incomplete, &mut excluded_files);
        }

        self.cleanup_local_files(
            context,
            processed_local_paths,
            &excluded_prefixes,
            &excluded_files,
            &self.config.target_dir,
        )
        .await
    }

    fn excluded_prefixes(
        &self,
        unscanned_dirs: &[String],
        time_skipped_dirs: &[String],
        incomplete_dirs: &[String],
    ) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let incomplete: Vec<&String> = unscanned_dirs
            .iter()
            .chain(time_skipped_dirs.iter())
            .chain(incomplete_dirs.iter())
            .collect();
        let prefixes = incomplete
            .iter()
            .filter_map(|dir| {
                path::local_dir(
                    &self.config.source_dir,
                    &self.config.target_dir,
                    dir,
                    self.config.flatten_mode,
                )
            })
            .collect::<Vec<_>>();
        let owned: Vec<String> = incomplete.into_iter().cloned().collect();
        let mut files = Vec::new();
        self.exclude_bdmv_outputs(&owned, &mut files);
        (prefixes, files)
    }

    /// BDMV 主片指针生成在 BDMV 根目录的上一级，不在被跳过/失败子目录的本地范围内。
    /// 保护它的精确输出路径（及平铺模式的标题文件），以免扫描树不完整时把仍存在的主片删掉。
    fn exclude_bdmv_outputs(&self, incomplete: &[String], excluded: &mut Vec<PathBuf>) {
        for dir in incomplete {
            let Some(index) = dir
                .find("/BDMV/")
                .or_else(|| dir.strip_suffix("/BDMV").map(|s| s.len()))
            else {
                continue;
            };
            let root = &dir[..index];
            if root.is_empty() {
                continue;
            }
            let dummy = format!("{root}/BDMV/STREAM/main.m2ts");
            let target = path::local_path(
                &dummy,
                "main.m2ts",
                &self.config.source_dir,
                &self.config.target_dir,
                self.config.flatten_mode,
                Some(root),
                &self.strm_exts,
                &HashSet::new(),
            );
            excluded.push(target);
        }
    }

    async fn cleanup_subtree(
        &self,
        context: &RunContext,
        scan_root: &str,
        processed_local_paths: HashSet<PathBuf>,
        unscanned_dirs: &[String],
        time_skipped_dirs: &[String],
        incomplete_dirs: &[String],
    ) -> Result<()> {
        if self.config.flatten_mode {
            warn!("平铺模式无法限定子树边界，局部运行跳过清理");
            return Ok(());
        }
        let Some(local_root) = path::local_dir(
            &self.config.source_dir,
            &self.config.target_dir,
            scan_root,
            false,
        ) else {
            warn!(scan_root, "无法映射当前目录的本地子树，局部运行跳过清理");
            return Ok(());
        };

        let (Ok(canonical_target), Ok(canonical_root)) = (
            std::fs::canonicalize(&self.config.target_dir),
            std::fs::canonicalize(&local_root),
        ) else {
            warn!(
                scan_root,
                local_root = %local_root.display(),
                "本地子树尚未建立或不可访问，局部运行跳过清理"
            );
            return Ok(());
        };
        if !canonical_root.starts_with(&canonical_target) {
            warn!(
                scan_root,
                local_root = %local_root.display(),
                target_dir = %self.config.target_dir.display(),
                "本地子树不在任务输出目录内，局部运行跳过清理"
            );
            return Ok(());
        }

        let (excluded_prefixes, excluded_files) =
            self.excluded_prefixes(unscanned_dirs, time_skipped_dirs, incomplete_dirs);
        self.cleanup_local_files(
            context,
            processed_local_paths,
            &excluded_prefixes,
            &excluded_files,
            &local_root,
        )
        .await
    }

    async fn create_context(
        &self,
        stats: Arc<RunStats>,
        retry: Arc<RetryDirs>,
        force_strm: bool,
        ignore_dir_time: bool,
    ) -> Result<RunContext> {
        let client = self.client.clone();
        let me = client.me().await?;
        let download_exts = self.download_exts();
        let mut process_exts = self.strm_exts.clone();
        process_exts.extend(download_exts.iter().cloned());
        let sync_ignore_pattern = self
            .settings
            .sync
            .as_ref()
            .and_then(|sync| sync.ignore.as_deref())
            .filter(|pattern| !pattern.trim().is_empty())
            .map(Regex::new)
            .transpose()?;

        Ok(RunContext {
            client,
            http: reqwest::Client::builder()
                .user_agent(format!("AutoFilm/{}", env!("CARGO_PKG_VERSION")))
                .connect_timeout(CONNECT_TIMEOUT)
                .build()?,
            server_url: self.server_url.clone(),
            base_path: me.base_path,
            download_semaphore: Arc::new(Semaphore::new(self.settings.download.concurrency.max(1))),
            download_exts,
            process_exts,
            sync_ignore_pattern,
            stats,
            force_strm,
            ignore_dir_time,
            retry_dirs: retry,
            failed_dirs: Mutex::new(HashSet::new()),
            created_dirs: Mutex::new(HashSet::new()),
        })
    }

    async fn dir_unchanged(
        &self,
        remote_dir: &str,
        remote_modified: Option<DateTime<Utc>>,
    ) -> bool {
        if !self.config.dir_time_check {
            return false;
        }
        let Some(remote_modified) = remote_modified else {
            return false;
        };
        let Some(local_dir) = path::local_dir(
            &self.config.source_dir,
            &self.config.target_dir,
            remote_dir,
            self.config.flatten_mode,
        ) else {
            return false;
        };
        local_dir_covers(&local_dir, remote_modified).await
    }

    // 这些 &mut 集合都是同一次扫描内的累积器（已处理路径、BDMV 合集、待扫描目录、
    // 时间同步队列），生命周期彼此独立，装箱成结构体只会引入借用冲突。
    #[allow(clippy::too_many_arguments)]
    async fn collect_and_process_paths(
        &self,
        context: Arc<RunContext>,
        scan_root: &str,
        processed_local_paths: &mut HashSet<PathBuf>,
        bdmv_collections: &mut HashMap<String, Vec<(String, ObjResp)>>,
        unscanned_dirs: &mut Vec<String>,
        time_skipped_dirs: &mut Vec<String>,
        incomplete_dirs: &mut Vec<String>,
        dir_times: &mut Vec<(PathBuf, DateTime<Utc>)>,
    ) -> Result<()> {
        let root_force =
            context.ignore_dir_time || context.retry_dirs.contains(&self.config.source_dir);
        let mut stack: Vec<(String, Option<DateTime<Utc>>, bool)> =
            vec![(scan_root.to_string(), None, root_force)];

        while let Some((dir_path, remote_modified, force)) = stack.pop() {
            if force {
                debug!("上次失败目录，强制重扫: {dir_path}");
            } else if context.retry_dirs.has_pending_under(&dir_path) {
                debug!("子树内有待重扫目录，本轮照常扫描: {dir_path}");
            } else if !context.ignore_dir_time
                && self.dir_unchanged(&dir_path, remote_modified).await
            {
                RunStats::inc(&context.stats.skipped_dir_count);
                time_skipped_dirs.push(dir_path.clone());
                if let Some(remote_modified) = remote_modified
                    && let Some(local_dir) = path::local_dir(
                        &self.config.source_dir,
                        &self.config.target_dir,
                        &dir_path,
                        self.config.flatten_mode,
                    )
                {
                    dir_times.push((local_dir, remote_modified));
                }
                debug!("目录时间未变化，跳过: {dir_path}");
                continue;
            }
            info!("读取目录: {dir_path}");
            let (content, complete) = match list_all_entries(&context.client, &dir_path).await {
                Ok((content, complete)) => (content, complete),
                Err(err) => {
                    RunStats::inc(&context.stats.failed_dir_count);
                    unscanned_dirs.push(dir_path.clone());
                    context.note_failed_dir(&dir_path);
                    warn!("扫描失败目录: {dir_path}（{err}），已记入待重扫");
                    continue;
                }
            };
            if !complete {
                RunStats::inc(&context.stats.failed_dir_count);
                incomplete_dirs.push(dir_path.clone());
                context.note_failed_dir(&dir_path);
                warn!("分页结果不完整，本轮跳过该目录并保留本地文件: {dir_path}");
                // 部分页不能作为 BDMV 主片候选集：先跳过整目录，等待下次强制重扫。
                continue;
            }
            RunStats::inc(&context.stats.scanned_dir_count);
            debug!(
                task_id = %self.config.id,
                dir_path = %dir_path,
                item_count = content.len(),
                "AList 目录扫描完成"
            );
            let mut files: Vec<(String, ObjResp)> = Vec::with_capacity(content.len());
            for item in content {
                let object = item.object;
                let full_path = join_alist_path(&dir_path, &object.name);

                if object.is_dir {
                    debug!(
                        task_id = %self.config.id,
                        dir_path = %full_path,
                        "发现 AList 子目录，加入扫描队列"
                    );
                    if let Some(time) = remote_dir_time(&object)
                        && let Some(local_dir) = path::local_dir(
                            &self.config.source_dir,
                            &self.config.target_dir,
                            &full_path,
                            self.config.flatten_mode,
                        )
                    {
                        dir_times.push((local_dir, time));
                    }
                    let child_force = force || context.retry_dirs.contains(&full_path);
                    stack.push((full_path, Some(object.modified), child_force));
                    continue;
                }
                RunStats::inc(&context.stats.discovered_file_count);
                files.push((full_path, object));
            }

            let iso_bases = Arc::new(self.iso_bases(&files));
            let mut batch: Vec<ScannedFile> = Vec::with_capacity(files.len());
            for (full_path, object) in files {
                match self
                    .classify_path(
                        &context,
                        &full_path,
                        &object,
                        &iso_bases,
                        processed_local_paths,
                    )
                    .await
                {
                    Ok(PathDecision::Process) => {
                        debug!(
                            task_id = %self.config.id,
                            path = %full_path,
                            "AList 路径加入当前目录批次"
                        );
                        batch.push(ScannedFile {
                            full_path,
                            object,
                            iso_bases: iso_bases.clone(),
                        });
                    }
                    Ok(PathDecision::Bdmv) => {
                        if let Some(root) = bdmv_root(&full_path) {
                            debug!(
                                task_id = %self.config.id,
                                path = %full_path,
                                "收集 BDMV 主片候选文件"
                            );
                            bdmv_collections
                                .entry(root)
                                .or_default()
                                .push((full_path, object));
                            RunStats::inc(&context.stats.bdmv_collection_count);
                        }
                    }
                    Ok(PathDecision::Skip) => {}
                    Err(err) => {
                        RunStats::inc(&context.stats.failed_path_count);
                        context.note_failed_dir(remote_parent(&full_path));
                        warn!("判断是否需要处理失败，已跳过 {full_path}（{err}）");
                    }
                }
            }

            if !batch.is_empty() {
                let count = batch.len();
                self.process_paths(context.clone(), batch).await?;
                info!("目录处理完成: {dir_path}（{count} 个文件）");
            }
        }

        Ok(())
    }

    async fn classify_path(
        &self,
        context: &RunContext,
        full_path: &str,
        object: &ObjResp,
        iso_bases: &HashSet<String>,
        processed_local_paths: &mut HashSet<PathBuf>,
    ) -> Result<PathDecision> {
        if full_path.contains("@eaDir")
            || full_path.contains("Thumbs.db")
            || full_path.contains(".DS_Store")
        {
            debug!(path = %full_path, "跳过系统文件");
            RunStats::inc(&context.stats.filtered_file_count);
            return Ok(PathDecision::Skip);
        }

        if full_path.contains("/BDMV/") && !is_bdmv_file(full_path, &object.name) {
            debug!(path = %full_path, "跳过 BDMV 内部非主片候选文件");
            RunStats::inc(&context.stats.filtered_file_count);
            return Ok(PathDecision::Skip);
        }

        let suffix = suffix_of(&object.name);
        if !context.process_exts.contains(&suffix) {
            debug!(path = %full_path, suffix = %suffix, "文件后缀不在处理列表中");
            RunStats::inc(&context.stats.filtered_file_count);
            return Ok(PathDecision::Skip);
        }
        RunStats::inc(&context.stats.matched_file_count);

        if is_bdmv_file(full_path, &object.name) {
            return Ok(PathDecision::Bdmv);
        }

        let local_path = self.local_path(full_path, &object.name, iso_bases);
        processed_local_paths.insert(local_path.clone());

        let force_strm = context.force_strm && self.strm_exts.contains(&suffix);
        let existing = if self.config.overwrite || force_strm {
            None
        } else {
            match fs::metadata(&local_path).await {
                Ok(metadata) => Some(metadata),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            }
        };

        if let Some(metadata) = existing {
            if !self.strm_exts.contains(&suffix)
                && context.download_exts.contains(&suffix)
                && companion_file_is_stale(
                    &metadata,
                    object.size.max(0) as u64,
                    &remote_timestamps(object),
                )
            {
                debug!(path = %full_path, local_path = %local_path.display(), "伴生文件已过期或大小不一致，重新处理");
                return Ok(PathDecision::Process);
            }
            debug!(path = %full_path, local_path = %local_path.display(), "本地文件已存在，跳过处理");
            self.follow_remote_time(&local_path, object).await;
            if local_path.extension().and_then(|ext| ext.to_str()) == Some("strm") {
                RunStats::inc(&context.stats.strm_skipped_count);
            } else {
                RunStats::inc(&context.stats.attachment_skipped_count);
            }
            return Ok(PathDecision::Skip);
        }

        Ok(PathDecision::Process)
    }

    async fn process_paths(&self, context: Arc<RunContext>, files: Vec<ScannedFile>) -> Result<()> {
        futures_util::stream::iter(files)
            .for_each_concurrent(self.settings.concurrency.max(1), |file| {
                let context = context.clone();
                self.process_path_logged(context, file)
            })
            .await;

        Ok(())
    }

    async fn process_path_logged(&self, context: Arc<RunContext>, file: ScannedFile) {
        let ScannedFile {
            full_path,
            object,
            iso_bases,
        } = file;
        if let Err(err) = self
            .process_path(&context, &full_path, &object, &iso_bases)
            .await
        {
            RunStats::inc(&context.stats.failed_path_count);
            context.note_failed_dir(remote_parent(&full_path));
            warn!("处理失败，已跳过 {full_path}（{err}）");
        }
    }

    async fn process_path(
        &self,
        context: &RunContext,
        full_path: &str,
        object: &ObjResp,
        iso_bases: &HashSet<String>,
    ) -> Result<()> {
        debug!(
            task_id = %self.config.id,
            path = %full_path,
            "正在处理 AList 路径"
        );

        let local_path = self.local_path(full_path, &object.name, iso_bases);
        if !local_path.starts_with(&self.config.target_dir) {
            return Err(Error::UnsafeLocalPath { path: local_path });
        }
        debug!(
            task_id = %self.config.id,
            remote_path = %full_path,
            local_path = %local_path.display(),
            "已计算本地目标路径"
        );
        if let Some(parent) = local_path.parent() {
            context.ensure_dir(parent).await?;
        }

        let url = download_url(
            &context.server_url,
            &context.base_path,
            full_path,
            &object.sign,
        );
        if local_path.extension().and_then(|ext| ext.to_str()) == Some("strm") {
            let existed_before = fs::try_exists(&local_path).await?;
            debug!(
                task_id = %self.config.id,
                remote_path = %full_path,
                local_path = %local_path.display(),
                "正在写入 strm 文件"
            );
            let temp_path = temp_file_path(&local_path);
            if let Err(err) = fs::write(&temp_path, url).await {
                let _ = fs::remove_file(&temp_path).await;
                return Err(err.into());
            }
            if let Err(err) = fs::rename(&temp_path, &local_path).await {
                let _ = fs::remove_file(&temp_path).await;
                return Err(err.into());
            }
            if existed_before {
                RunStats::inc(&context.stats.strm_updated_count);
                info!("更新: {}", local_path.display());
            } else {
                RunStats::inc(&context.stats.strm_created_count);
                info!("生成: {}", local_path.display());
            }
            self.follow_remote_time(&local_path, object).await;
        } else {
            let existed_before = fs::try_exists(&local_path).await?;
            debug!(
                task_id = %self.config.id,
                remote_path = %full_path,
                local_path = %local_path.display(),
                "正在下载 AList 伴生文件"
            );
            self.download_file(context, &url, &local_path).await?;
            if existed_before {
                RunStats::inc(&context.stats.attachment_updated_count);
                info!("更新: {}", local_path.display());
            } else {
                RunStats::inc(&context.stats.attachment_downloaded_count);
                info!("下载: {}", local_path.display());
            }
            self.follow_remote_time(&local_path, object).await;
        }

        Ok(())
    }

    async fn follow_remote_time(&self, local_path: &Path, object: &ObjResp) {
        let Some(time) = remote_time(object) else {
            debug!(path = %local_path.display(), "远端时间无效，跳过设置文件时间");
            return;
        };
        if local_time_matches(local_path, time).await {
            return;
        }
        if let Err(err) = set_local_time(local_path, time).await {
            warn!("设置文件时间失败 {}（{err}）", local_path.display());
        }
    }

    async fn apply_dir_times(&self, mut dir_times: Vec<(PathBuf, DateTime<Utc>)>) {
        if dir_times.is_empty() {
            return;
        }
        dir_times.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));

        let total = dir_times.len();
        let mut applied = 0usize;
        let mut failed = 0usize;
        for (path, time) in dir_times {
            if !fs::try_exists(&path).await.unwrap_or(false) {
                continue;
            }
            if local_time_matches(&path, time).await {
                continue;
            }
            match set_local_time(&path, time).await {
                Ok(()) => applied += 1,
                Err(err) => {
                    failed += 1;
                    debug!(path = %path.display(), "设置目录时间失败: {err}");
                }
            }
        }
        info!("目录时间已跟随远端：设置 {applied} 个，失败 {failed} 个，共 {total} 个");
    }

    async fn download_file(
        &self,
        context: &RunContext,
        url: &str,
        local_path: &Path,
    ) -> Result<()> {
        let _permit = context
            .download_semaphore
            .acquire()
            .await
            .expect("semaphore open");
        let response = context.http.get(url).send().await?;
        let status = response.status();
        if status != StatusCode::OK {
            return Err(Error::DownloadStatus {
                status,
                url: url.to_string(),
            });
        }
        if let Some(length) = response.content_length()
            && length > MAX_ATTACHMENT_BYTES
        {
            return Err(Error::DownloadTooLarge {
                size: length,
                limit: MAX_ATTACHMENT_BYTES,
                url: url.to_string(),
            });
        }

        let temp_path = temp_file_path(local_path);
        if let Err(err) = stream_to_file(response, &temp_path, url).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(err);
        }
        if let Err(err) = fs::rename(&temp_path, local_path).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(err.into());
        }
        Ok(())
    }

    async fn cleanup_local_files(
        &self,
        context: &RunContext,
        processed_local_paths: HashSet<PathBuf>,
        excluded_prefixes: &[PathBuf],
        excluded_files: &[PathBuf],
        local_root: &Path,
    ) -> Result<()> {
        info!("检查目录: {}", local_root.display());
        let all_local_files = collect_local_files(local_root, self.config.flatten_mode).await?;
        let mut files_to_delete = all_local_files
            .difference(&processed_local_paths)
            .filter(|path| path.starts_with(local_root))
            .filter(|path| {
                !excluded_prefixes
                    .iter()
                    .any(|prefix| path.starts_with(prefix))
            })
            .filter(|path| !excluded_files.contains(path))
            .cloned()
            .collect::<HashSet<_>>();

        files_to_delete.retain(|path| {
            let ignored = context.sync_ignore_pattern.as_ref().is_some_and(|regex| {
                regex.is_match(
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(""),
                )
            });
            if ignored {
                RunStats::inc(&context.stats.local_delete_ignored_count);
            }
            !ignored
        });

        if let Some(protection_config) = self.sync_smart_protection() {
            let mut protection = ProtectionManager::new(
                self.config.target_dir.clone(),
                &self.config.id,
                protection_config,
            )
            .await?;
            files_to_delete = protection
                .process(files_to_delete, &processed_local_paths)
                .await?;
        }

        let mut deleted_parents: HashSet<PathBuf> = HashSet::new();
        for file_path in files_to_delete {
            match fs::try_exists(&file_path).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(err) => {
                    warn!("检查文件失败，已跳过 {}（{err}）", file_path.display());
                    continue;
                }
            }

            match fs::remove_file(&file_path).await {
                Ok(()) => {
                    RunStats::inc(&context.stats.local_deleted_count);
                    info!("删除: {}", file_path.display());
                    if let Some(parent) = file_path.parent() {
                        deleted_parents.insert(parent.to_path_buf());
                    }
                }
                Err(err) => {
                    warn!("删除失败，已跳过 {}（{err}）", file_path.display());
                }
            }
        }

        let mut deleted_parents: Vec<PathBuf> = deleted_parents.into_iter().collect();
        deleted_parents.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let mut visited: HashSet<PathBuf> = HashSet::new();
        for parent in deleted_parents {
            if let Err(err) = remove_empty_parents(Some(&parent), local_root, &mut visited).await {
                warn!("清理空目录失败 {}（{err}）", parent.display());
            }
        }

        context
            .created_dirs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();

        Ok(())
    }

    fn finalize_bdmv_paths(
        &self,
        collections: HashMap<String, Vec<(String, ObjResp)>>,
    ) -> Vec<(String, ObjResp)> {
        collections
            .into_values()
            .filter_map(|files| {
                let selected = files.into_iter().max_by_key(|(_, object)| object.size);
                if let Some((full_path, object)) = selected.as_ref() {
                    info!(
                        "选择 BDMV 主片: {full_path}（{}）",
                        format_size(object.size)
                    );
                }
                selected
            })
            .collect()
    }

    fn local_path(&self, full_path: &str, name: &str, iso_bases: &HashSet<String>) -> PathBuf {
        let bdmv_root = is_bdmv_file(full_path, name)
            .then(|| bdmv_root(full_path))
            .flatten();
        path::local_path(
            full_path,
            name,
            &self.config.source_dir,
            &self.config.target_dir,
            self.config.flatten_mode,
            bdmv_root.as_deref(),
            &self.strm_exts,
            iso_bases,
        )
    }

    fn iso_bases(&self, files: &[(String, ObjResp)]) -> HashSet<String> {
        if !self.strm_exts.contains(ISO_EXT) {
            return HashSet::new();
        }
        files
            .iter()
            .filter(|(_, object)| suffix_of(&object.name) == ISO_EXT)
            .filter_map(|(_, object)| object.name.get(..object.name.len() - ISO_EXT.len()))
            .filter(|base| !base.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn download_exts(&self) -> HashSet<String> {
        if !self.settings.download.enable || self.config.flatten_mode {
            return HashSet::new();
        }

        let mut exts = HashSet::new();
        if self.settings.download.subtitle {
            exts.extend(SUBTITLE_EXTS.iter().map(|ext| ext.to_string()));
        }
        if self.settings.download.image {
            exts.extend(IMAGE_EXTS.iter().map(|ext| ext.to_string()));
        }
        if self.settings.download.nfo {
            exts.extend(NFO_EXTS.iter().map(|ext| ext.to_string()));
        }
        exts.extend(
            self.settings
                .download
                .other_ext
                .iter()
                .filter_map(|ext| normalize_ext(ext)),
        );
        exts
    }

    fn sync_enabled(&self) -> bool {
        self.settings.sync.as_ref().is_some_and(|sync| sync.enabled)
    }

    fn sync_smart_protection(&self) -> Option<&SmartProtectionConfig> {
        self.settings
            .sync
            .as_ref()
            .and_then(|sync| sync.smart_protection.as_ref())
            .filter(|config| config.enabled)
    }
}

fn remote_parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &path[..index],
    }
}

fn normalize_remote_dir(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    format!("/{}", segments.join("/"))
}

fn remote_is_under(path: &str, root: &str) -> bool {
    let path = normalize_remote_dir(path);
    let root = normalize_remote_dir(root);
    if root == "/" {
        return true;
    }
    path == root || path.starts_with(&format!("{root}/"))
}

const MAX_LIST_PAGES: i32 = 512;

async fn list_all_entries(client: &Client, dir_path: &str) -> Result<(Vec<ObjLabelResp>, bool)> {
    let first = client.fs_list(FsListReq::all_refreshed(dir_path)).await?;
    let mut entries = first.content;
    let total = first.total.max(0) as usize;
    let more = first.has_more.unwrap_or(entries.len() < total);
    let total_valid = first.total >= 0 && entries.len() <= total;
    if total_valid && !more && entries.len() == total {
        return Ok((entries, true));
    }

    let page_size = match first.per_page.unwrap_or(0) {
        size if size > 0 => size,
        _ => match i32::try_from(entries.len()) {
            Ok(size) if size > 0 => size,
            _ => {
                debug!(dir_path, total, "服务端未给出分页大小，无法确认分页完整");
                return Ok((entries, false));
            }
        },
    };
    // total 必须能由整页容量容纳，否则服务端分页元数据自相矛盾。
    let Some(page_capacity) = total
        .checked_add(page_size as usize - 1)
        .map(|n| n / page_size as usize)
    else {
        return Ok((entries, false));
    };
    if page_capacity == 0 || page_capacity > MAX_LIST_PAGES as usize {
        return Ok((entries, false));
    }

    let mut seen: HashSet<String> = entries
        .iter()
        .map(|item| item.object.name.clone())
        .collect();
    let mut page = 1;
    loop {
        page += 1;
        if page > MAX_LIST_PAGES || page as usize > page_capacity {
            warn!(dir_path, "列目录页数超过上限，已停止翻页");
            let complete = total_valid && entries.len() == total;
            return Ok((entries, complete));
        }
        let resp = client
            .fs_list(FsListReq {
                path: dir_path.to_string(),
                password: String::new(),
                refresh: false,
                page,
                per_page: page_size,
            })
            .await?;

        let resp_more = resp.has_more.unwrap_or(true);
        let before = entries.len();
        for item in resp.content {
            if seen.insert(item.object.name.clone()) {
                entries.push(item);
            }
        }
        if entries.len() == before {
            return Ok((entries, false));
        }
        if !resp_more {
            let complete = total_valid && entries.len() == total;
            return Ok((entries, complete));
        }
        if entries.len() >= total {
            // 服务端仍称有更多页，声明的总数与实际进度矛盾，不能据此清理。
            return Ok((entries, false));
        }
    }
}

async fn local_dir_covers(local_dir: &Path, remote_modified: DateTime<Utc>) -> bool {
    if remote_modified.timestamp() <= 0 {
        return false;
    }
    let Ok(metadata) = fs::metadata(local_dir).await else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    elapsed.as_secs() as i64 >= remote_modified.timestamp()
}

fn remote_time(object: &ObjResp) -> Option<DateTime<Utc>> {
    [object.created, object.modified]
        .into_iter()
        .find(|time| time.timestamp() > 0)
}

fn remote_dir_time(object: &ObjResp) -> Option<DateTime<Utc>> {
    [object.modified, object.created]
        .into_iter()
        .find(|time| time.timestamp() > 0)
}

fn remote_timestamps(object: &ObjResp) -> [i64; 2] {
    [object.created.timestamp(), object.modified.timestamp()]
}

async fn local_time_matches(path: &Path, time: DateTime<Utc>) -> bool {
    let Ok(metadata) = fs::metadata(path).await else {
        return false;
    };
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|elapsed| elapsed.as_secs() as i64 == time.timestamp())
}

async fn set_local_time(path: &Path, time: DateTime<Utc>) -> Result<()> {
    let stamp = FileTime::from_unix_time(time.timestamp(), time.timestamp_subsec_nanos());
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || filetime::set_file_times(&path, stamp, stamp))
        .await
        .map_err(std::io::Error::other)??;
    Ok(())
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs_f64();
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        let total = duration.as_secs();
        format!("{}m{:02}s", total / 60, total % 60)
    }
}

fn format_size(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn temp_file_path(local_path: &Path) -> PathBuf {
    match (local_path.parent(), local_path.file_name()) {
        (Some(parent), Some(name)) => {
            let mut name = name.to_os_string();
            name.push(".part");
            parent.join(name)
        }
        _ => local_path.with_extension("part"),
    }
}

async fn stream_to_file(response: reqwest::Response, path: &Path, url: &str) -> Result<()> {
    // 网络分片通常只有 8-16KB，直接逐片落盘会让每个分片都派发一次阻塞写任务；
    // 先攒到 256KB 再写，能显著减少下载期的大文件 I/O 次数。
    const WRITE_BUFFER: usize = 256 * 1024;
    let mut file = tokio::io::BufWriter::with_capacity(WRITE_BUFFER, fs::File::create(path).await?);
    let mut written = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        written += chunk.len() as u64;
        if written > MAX_ATTACHMENT_BYTES {
            return Err(Error::DownloadTooLarge {
                size: written,
                limit: MAX_ATTACHMENT_BYTES,
                url: url.to_string(),
            });
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use alist::Authentication::Token;

    use super::*;
    fn test_config(target_dir: PathBuf) -> Config {
        Config {
            id: "test".to_string(),
            cron: None,
            alist: "test-alist".to_string(),
            source_dir: "/source".to_string(),
            target_dir,
            flatten_mode: true,
            overwrite: true,
            dir_time_check: false,
        }
    }

    fn test_settings() -> GlobalConfig {
        GlobalConfig {
            concurrency: 1,
            ..GlobalConfig::default()
        }
    }

    fn test_object(name: &str) -> ObjResp {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "size": 1,
            "is_dir": false,
            "modified": "2024-01-01T00:00:00Z",
            "created": "2024-01-01T00:00:00Z",
            "sign": "",
            "thumb": "",
            "type": 0,
            "hashinfo": "",
        }))
        .expect("test object should deserialize")
    }

    fn test_context() -> RunContext {
        RunContext {
            client: Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            http: reqwest::Client::new(),
            server_url: "http://127.0.0.1:5244".to_string(),
            base_path: String::new(),
            download_semaphore: Arc::new(Semaphore::new(1)),
            download_exts: HashSet::new(),
            process_exts: HashSet::new(),
            sync_ignore_pattern: None,
            stats: Arc::new(RunStats::new()),
            force_strm: false,
            ignore_dir_time: false,
            retry_dirs: Arc::new(RetryDirs::empty()),
            failed_dirs: Mutex::new(HashSet::new()),
            created_dirs: Mutex::new(HashSet::new()),
        }
    }

    #[tokio::test]
    async fn process_paths_logs_item_errors_and_continues() {
        let unique = format!(
            "autofilm-process-error-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let target_dir = std::env::temp_dir().join(unique);
        fs::write(&target_dir, b"not a directory").await.unwrap();

        let runner = Alist2Strm::new(
            test_config(target_dir.clone()),
            test_settings(),
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );
        let context = Arc::new(test_context());
        let files = vec![ScannedFile::plain(
            "/source/movie.mkv".to_string(),
            test_object("movie.mkv"),
        )];

        let result = runner.process_paths(context, files).await;
        let _ = fs::remove_file(&target_dir).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn process_paths_waits_for_whole_batch() {
        let unique = format!(
            "autofilm-batch-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let target_dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&target_dir).await.unwrap();

        let client = Arc::new(
            Client::new("http://127.0.0.1:5244")
                .unwrap()
                .with_authentication(Token("token".to_string())),
        );
        let runner = Alist2Strm::new(
            test_config(target_dir.clone()),
            GlobalConfig {
                concurrency: 3,
                ..GlobalConfig::default()
            },
            client,
            "http://127.0.0.1:5244".to_string(),
        );
        let context = Arc::new(test_context());
        let files: Vec<ScannedFile> = (1..=6)
            .map(|index| {
                let name = format!("movie-{index}.mkv");
                ScannedFile::plain(format!("/source/{name}"), test_object(&name))
            })
            .collect();

        runner.process_paths(context.clone(), files).await.unwrap();

        for index in 1..=6 {
            assert!(
                target_dir.join(format!("movie-{index}.strm")).exists(),
                "批次文件 {index} 未落盘"
            );
        }
        assert_eq!(context.stats.strm_created_count.load(Ordering::Relaxed), 6);

        let _ = fs::remove_dir_all(&target_dir).await;
    }

    #[tokio::test]
    async fn iso_source_generates_iso_strm_suffix() {
        let unique = format!(
            "autofilm-iso-strm-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let target_dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&target_dir).await.unwrap();

        let config = test_config(target_dir.clone());
        let settings = GlobalConfig {
            strm_ext: vec!["ISO".to_string(), ".iso".to_string()],
            ..test_settings()
        };
        let runner = Alist2Strm::new(
            config,
            settings,
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );
        let context = Arc::new(test_context());
        let files = vec![ScannedFile::plain(
            "/source/沙丘.iso".to_string(),
            test_object("沙丘.iso"),
        )];

        runner.process_paths(context, files).await.unwrap();

        let expected = target_dir.join("沙丘.iso.strm");
        assert!(expected.exists(), "应生成 {}", expected.display());
        assert!(!target_dir.join("沙丘.strm").exists(), "ISO 不应丢掉源后缀");
        let content = fs::read_to_string(&expected).await.unwrap();
        assert!(
            content.starts_with("http://127.0.0.1:5244/d/source/"),
            "strm 内容应为下载直链: {content}"
        );

        let _ = fs::remove_dir_all(&target_dir).await;
    }

    #[tokio::test]
    async fn classify_path_only_accepts_configured_exts() {
        let unique = format!(
            "autofilm-strm-ext-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let target_dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&target_dir).await.unwrap();

        let config = test_config(target_dir.clone());
        let settings = GlobalConfig {
            strm_ext: vec![".iso".to_string()],
            ..test_settings()
        };
        let runner = Alist2Strm::new(
            config,
            settings,
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );

        let mut context = test_context();
        context.process_exts = HashSet::from([".iso".to_string()]);
        let mut processed = HashSet::new();

        let skipped = runner
            .classify_path(
                &context,
                "/source/movie.mkv",
                &test_object("movie.mkv"),
                &HashSet::new(),
                &mut processed,
            )
            .await
            .unwrap();
        assert_eq!(skipped, PathDecision::Skip, ".mkv 未配置时不应处理");
        assert!(processed.is_empty(), "被跳过的文件不应进入清理集合");

        let accepted = runner
            .classify_path(
                &context,
                "/source/movie.iso",
                &test_object("movie.iso"),
                &HashSet::new(),
                &mut processed,
            )
            .await
            .unwrap();
        assert_eq!(accepted, PathDecision::Process);
        assert!(
            processed.contains(&target_dir.join("movie.iso.strm")),
            "清理集合里应是 .iso.strm 而不是 .strm"
        );

        let _ = fs::remove_dir_all(&target_dir).await;
    }

    #[tokio::test]
    async fn companion_subtitle_follows_iso_naming() {
        let unique = format!(
            "autofilm-iso-companion-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let target_dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&target_dir).await.unwrap();

        let config = test_config(target_dir.clone());
        let settings = GlobalConfig {
            strm_ext: vec![".iso".to_string()],
            ..test_settings()
        };
        let runner = Alist2Strm::new(
            config,
            settings,
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );

        let iso = test_object("Movie.iso");
        let srt = test_object("Movie.zh-cn.srt");
        let files = vec![
            ("/source/Movie.iso".to_string(), iso.clone()),
            ("/source/Movie.zh-cn.srt".to_string(), srt.clone()),
        ];

        let iso_bases = runner.iso_bases(&files);
        assert!(iso_bases.contains("Movie"), "应识别出 ISO 基名");

        let mut context = test_context();
        context.process_exts = HashSet::from([".iso".to_string(), ".srt".to_string()]);
        let mut processed = HashSet::new();

        for (full_path, object) in &files {
            runner
                .classify_path(&context, full_path, object, &iso_bases, &mut processed)
                .await
                .unwrap();
        }

        assert!(processed.contains(&target_dir.join("Movie.iso.strm")));
        assert!(
            processed.contains(&target_dir.join("Movie.iso.zh-cn.srt")),
            "字幕应改名为 Movie.iso.zh-cn.srt，实际 {processed:?}"
        );
        assert!(
            !processed.contains(&target_dir.join("Movie.zh-cn.srt")),
            "不应再按原名登记字幕"
        );

        let _ = fs::remove_dir_all(&target_dir).await;
    }

    #[tokio::test]
    async fn iso_companion_is_downloaded_with_iso_infix() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("应能启动本地桩服务");
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};

            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let body = "1\n00:00:01,000 --> 00:00:02,000\n字幕\n";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.flush().await;
            }
        });

        let target_dir = std::env::temp_dir().join(format!(
            "autofilm-iso-download-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&target_dir).await.unwrap();

        let settings = GlobalConfig {
            strm_ext: vec![".iso".to_string()],
            ..test_settings()
        };
        let runner = Alist2Strm::new(
            test_config(target_dir.clone()),
            settings,
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );

        let mut context = test_context();
        context.server_url = format!("http://{addr}");
        let iso_bases = HashSet::from(["Movie".to_string()]);
        runner
            .process_path(
                &context,
                "/source/Movie.zh-cn.srt",
                &test_object("Movie.zh-cn.srt"),
                &iso_bases,
            )
            .await
            .expect("伴生文件应下载成功");

        assert!(
            target_dir.join("Movie.iso.zh-cn.srt").exists(),
            "字幕应以 Movie.iso.zh-cn.srt 落盘"
        );
        assert!(!target_dir.join("Movie.zh-cn.srt").exists());

        let _ = fs::remove_dir_all(&target_dir).await;
    }

    #[tokio::test]
    async fn iso_bases_are_empty_without_iso_in_strm_exts() {
        let target_dir = std::env::temp_dir().join(format!(
            "autofilm-iso-bases-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let runner = Alist2Strm::new(
            test_config(target_dir),
            test_settings(),
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );

        let files = vec![("/source/Movie.iso".to_string(), test_object("Movie.iso"))];
        assert!(
            runner.iso_bases(&files).is_empty(),
            "未配置 .iso 时不应产生 ISO 上下文"
        );
    }

    #[test]
    fn temp_file_path_keeps_original_name() {
        let local = Path::new("/media/ani/movie.zh.ass");
        assert_eq!(
            temp_file_path(local),
            PathBuf::from("/media/ani/movie.zh.ass.part")
        );
    }

    #[test]
    fn remote_parent_returns_containing_directory() {
        assert_eq!(
            remote_parent("/媒体库/电影/甲/movie.mkv"),
            "/媒体库/电影/甲"
        );
        assert_eq!(remote_parent("/movie.mkv"), "/");
        assert_eq!(remote_parent("movie.mkv"), "/");
    }

    #[test]
    fn remote_dir_time_prefers_modified() {
        let mut object = test_object("电影");
        object.created = "2022-05-01T10:00:00Z".parse().unwrap();
        object.modified = "2023-06-02T11:00:00Z".parse().unwrap();
        assert_eq!(remote_dir_time(&object), Some(object.modified));

        object.modified = "0001-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(remote_dir_time(&object), Some(object.created));
    }

    #[tokio::test]
    async fn local_dir_covers_compares_timestamps() {
        let root = std::env::temp_dir().join(format!(
            "autofilm-dir-covers-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).await.unwrap();
        let probe = root.join("probe");
        fs::write(&probe, b"x").await.unwrap();

        let stamp: DateTime<Utc> = "2022-01-02T03:04:05Z".parse().unwrap();
        set_local_time(&probe, stamp).await.unwrap();

        assert!(
            local_dir_covers(&probe, stamp).await,
            "两边时间一致说明子树没变化"
        );
        assert!(
            !local_dir_covers(&probe, stamp + chrono::Duration::seconds(1)).await,
            "远端更晚时必须扫描"
        );
        assert!(
            !local_dir_covers(&root.join("missing"), stamp).await,
            "本地目录不存在时必须扫描"
        );
        assert!(
            !local_dir_covers(&probe, "0001-01-01T00:00:00Z".parse().unwrap()).await,
            "远端时间为零值时不能跳过"
        );

        fs::remove_dir_all(&root).await.ok();
    }

    #[test]
    fn remote_time_prefers_created_and_falls_back_to_modified() {
        let mut object = test_object("movie.mkv");
        object.created = "2022-05-01T10:00:00Z".parse().unwrap();
        object.modified = "2023-06-02T11:00:00Z".parse().unwrap();
        assert_eq!(remote_time(&object), Some(object.created));

        object.created = "0001-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(remote_time(&object), Some(object.modified));

        object.modified = "0001-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(remote_time(&object), None, "两个时间都无效时不应设置时间");
    }

    #[tokio::test]
    async fn set_local_time_applies_to_files_and_directories() {
        let root = std::env::temp_dir().join(format!(
            "autofilm-file-time-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = root.join("电影");
        fs::create_dir_all(&dir).await.unwrap();
        let file = dir.join("movie.strm");
        fs::write(&file, "http://example.com/movie.mkv")
            .await
            .unwrap();

        let stamp: DateTime<Utc> = "2022-01-02T03:04:05Z".parse().unwrap();
        set_local_time(&file, stamp).await.unwrap();

        let mtime = fs::metadata(&file).await.unwrap().modified().unwrap();
        let secs = mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert_eq!(secs, stamp.timestamp(), "文件 mtime 应等于远端创建时间");

        match set_local_time(&dir, stamp).await {
            Ok(()) => {
                let mtime = fs::metadata(&dir).await.unwrap().modified().unwrap();
                let secs = mtime
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs() as i64;
                assert_eq!(secs, stamp.timestamp(), "目录 mtime 应等于远端创建时间");
            }
            Err(err) => eprintln!("当前平台无法设置目录时间，跳过断言: {err}"),
        }

        fs::remove_dir_all(&root).await.ok();
    }

    #[tokio::test]
    async fn local_time_matches_uses_second_precision() {
        let root = std::env::temp_dir().join(format!(
            "autofilm-time-match-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).await.unwrap();
        let file = root.join("movie.strm");
        fs::write(&file, "http://example.com/movie.mkv")
            .await
            .unwrap();

        let stamp: DateTime<Utc> = "2022-01-02T03:04:05Z".parse().unwrap();
        set_local_time(&file, stamp).await.unwrap();
        assert!(
            local_time_matches(&file, stamp).await,
            "同一秒应判定为已对齐"
        );
        assert!(
            !local_time_matches(&file, stamp + chrono::Duration::seconds(1)).await,
            "相差一秒应判定为未对齐"
        );

        fs::remove_dir_all(&root).await.ok();
    }

    #[tokio::test]
    async fn aligned_companion_file_is_not_stale() {
        let root = std::env::temp_dir().join(format!(
            "autofilm-stale-time-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).await.unwrap();
        let file = root.join("movie.zh.ass");
        fs::write(&file, b"subtitle").await.unwrap();
        let size = 8;

        let stamp: DateTime<Utc> = "2022-01-02T03:04:05Z".parse().unwrap();
        set_local_time(&file, stamp).await.unwrap();
        let created = stamp.timestamp();
        let modified = created + 3600;
        let metadata = fs::metadata(&file).await.unwrap();

        assert!(
            !companion_file_is_stale(&metadata, size, &[created, modified]),
            "已对齐的文件不应判定为过期"
        );
        assert!(
            companion_file_is_stale(&metadata, size + 1024, &[created, modified]),
            "远端体积变大应重新下载"
        );
        assert!(
            companion_file_is_stale(&metadata, size, &[created + 7200, modified + 7200]),
            "远端时间前移应重新下载"
        );

        fs::remove_dir_all(&root).await.ok();
    }

    #[tokio::test]
    async fn existing_strm_is_skipped_without_overwrite() {
        let target_dir = std::env::temp_dir().join(format!(
            "autofilm-strm-existing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&target_dir).await.unwrap();

        let mut config = test_config(target_dir.clone());
        config.overwrite = false;
        let runner = Alist2Strm::new(
            config,
            test_settings(),
            Arc::new(
                Client::new("http://127.0.0.1:5244")
                    .unwrap()
                    .with_authentication(Token("token".to_string())),
            ),
            "http://127.0.0.1:5244".to_string(),
        );
        let mut context = test_context();
        context.process_exts = HashSet::from([".mkv".to_string()]);
        let mut processed = HashSet::new();
        let object = test_object("movie.mkv");
        let local = target_dir.join("movie.strm");

        fs::write(&local, "http://old.example.com/d/source/movie.mkv")
            .await
            .unwrap();
        let decision = runner
            .classify_path(
                &context,
                "/source/movie.mkv",
                &object,
                &HashSet::new(),
                &mut processed,
            )
            .await
            .unwrap();
        assert_eq!(decision, PathDecision::Skip, "本地存在时跳过");
        assert_eq!(
            context.stats.strm_skipped_count.load(Ordering::Relaxed),
            1,
            "跳过的 strm 要计入跳过统计"
        );
        assert!(
            processed.contains(&local),
            "跳过也必须登记到清理集合，否则会被当成远端已删除"
        );
        assert_eq!(
            fs::read_to_string(&local).await.unwrap(),
            "http://old.example.com/d/source/movie.mkv"
        );

        fs::remove_dir_all(&target_dir).await.ok();
    }

    #[tokio::test]
    async fn listing_refreshes_first_page_and_follows_pagination() {
        fn item(name: &str) -> serde_json::Value {
            serde_json::json!({
                "name": name,
                "size": 1,
                "is_dir": false,
                "modified": "2024-01-01T00:00:00Z",
                "created": "2024-01-01T00:00:00Z",
                "sign": "",
                "thumb": "",
                "type": 0,
                "hashinfo": ""
            })
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("应能启动本地桩服务");
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;

            let mut bodies = Vec::new();
            for page in 1..=2 {
                let (mut socket, _) = listener.accept().await.expect("应收到请求");
                bodies.push(read_http_body(&mut socket).await);

                let (content, has_more) = if page == 1 {
                    (vec![item("a.mkv"), item("b.mkv")], true)
                } else {
                    (vec![item("c.mkv")], false)
                };
                let payload = serde_json::json!({
                    "code": 200,
                    "message": "success",
                    "data": {
                        "content": content,
                        "total": 3,
                        "has_more": has_more,
                        "page": page,
                        "per_page": 2,
                        "readme": "",
                        "header": "",
                        "write": true,
                        "provider": "Local"
                    }
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
            bodies
        });

        let client = Client::new(format!("http://{addr}")).unwrap();
        let (entries, complete) = list_all_entries(&client, "/media")
            .await
            .expect("分页应成功");
        assert!(complete, "正常分页应确认完整");
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.object.name.as_str())
                .collect::<Vec<_>>(),
            vec!["a.mkv", "b.mkv", "c.mkv"],
            "必须补齐第二页，否则后面的文件会被当成远端已删除"
        );

        let bodies = server.await.unwrap();
        assert!(
            bodies[0].contains("\"refresh\":true"),
            "首页必须强制刷新目录缓存: {}",
            bodies[0]
        );
        assert!(
            bodies[1].contains("\"refresh\":false") && bodies[1].contains("\"page\":2"),
            "后续页读同一份缓存即可: {}",
            bodies[1]
        );
    }

    #[tokio::test]
    async fn incomplete_pagination_is_not_authoritative_for_cleanup() {
        use tokio::io::AsyncWriteExt;
        // 第一页只有 a，total=3 且 per_page=2；第二页重复第一页且仍称有更多。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = read_http_body(&mut socket).await;
                let payload = serde_json::json!({
                    "code": 200, "message": "success",
                    "data": {
                        "content": [{
                            "name": "a.mkv", "size": 1, "is_dir": false,
                            "modified": "2024-01-01T00:00:00Z",
                            "created": "2024-01-01T00:00:00Z",
                            "sign": "", "thumb": "", "type": 0, "hashinfo": ""
                        }],
                        "total": 3, "has_more": true, "page": 1, "per_page": 2,
                        "readme": "", "header": "", "write": true, "provider": "Local"
                    }
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
        });
        let client = Client::new(format!("http://{addr}")).unwrap();
        let (entries, complete) = list_all_entries(&client, "/media")
            .await
            .expect("已知页仍返回");
        assert_eq!(entries.len(), 1);
        assert!(!complete, "重复页不能作为完整扫描依据");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn missing_page_size_marks_scan_incomplete() {
        use tokio::io::AsyncWriteExt;
        // 无可用页大小时客户端会按第一页条目数补页，但服务端 total 不一致，不能作为完整依据。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_body(&mut socket).await;
            let payload = serde_json::json!({
                "code": 200, "message": "success",
                "data": {
                    "content": [],
                    "total": 3, "has_more": true, "page": 1, "per_page": 0,
                    "readme": "", "header": "", "write": true, "provider": "Local"
                }
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            // 客户端读完响应前不要关闭连接；Windows 上立即关闭可能触发 RST 丢失响应。
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let client = Client::new(format!("http://{addr}")).unwrap();
        let result = list_all_entries(&client, "/media").await;
        server.await.unwrap();
        let (entries, complete) = result.unwrap();
        assert!(entries.is_empty());
        assert!(!complete, "缺少可用页大小无法补页时必须标记不完整");
    }

    #[tokio::test]
    async fn incomplete_bdmv_subdir_preserves_parent_movie_pointer() {
        let root = std::env::temp_dir().join(format!(
            "autofilm-bdmv-protect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("target");
        let movie_dir = target.join("movies").join("Movie");
        fs::create_dir_all(&movie_dir).await.unwrap();
        let pointer = runner_local_bdmv_pointer(&target, "/movies", "/movies/Movie");
        fs::create_dir_all(pointer.parent().unwrap()).await.unwrap();
        let stale = movie_dir.join("old.strm");
        let nested = movie_dir.join("BDMV").join("STREAM");
        fs::create_dir_all(&nested).await.unwrap();
        fs::write(nested.join("main.m2ts"), b"fake").await.unwrap();
        fs::write(&pointer, "http://example.invalid/movie")
            .await
            .unwrap();
        fs::write(&stale, "http://example.invalid/old")
            .await
            .unwrap();

        let mut config = test_config(target);
        config.source_dir = "/movies".to_string();
        config.flatten_mode = false;
        let runner = Alist2Strm::new(
            config,
            test_settings(),
            Arc::new(Client::new("http://127.0.0.1:5244").unwrap()),
            "http://127.0.0.1:5244".into(),
        );
        let mut context = test_context();
        context.process_exts = HashSet::from([".m2ts".to_string()]);
        let context = Arc::new(context);

        runner
            .cleanup_after_scan(
                &context,
                HashSet::new(),
                &["/movies/Movie/BDMV/STREAM".to_string()],
                &[],
                &[],
            )
            .await
            .unwrap();
        assert!(
            fs::try_exists(&pointer).await.unwrap(),
            "BDMV 子目录未完整扫描时，主片输出在上级也必须保留"
        );
        assert!(
            !fs::try_exists(&stale).await.unwrap(),
            "已扫描上级的过期普通文件仍可清理"
        );
        fs::remove_dir_all(&root).await.ok();
    }

    fn runner_local_bdmv_pointer(target: &Path, source: &str, root: &str) -> PathBuf {
        let dummy = format!("{root}/BDMV/STREAM/main.m2ts");
        path::local_path(
            &dummy,
            "main.m2ts",
            source,
            target,
            false,
            Some(root),
            &HashSet::from([".m2ts".to_string()]),
            &HashSet::new(),
        )
    }

    async fn read_http_body(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;

        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        while let Ok(read) = socket.read(&mut chunk).await {
            if read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&buf);
            if let Some(head_end) = text.find("\r\n\r\n") {
                let length = text[..head_end]
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if buf.len() >= head_end + 4 + length {
                    let body = &text[head_end + 4..];
                    return body.to_string();
                }
            }
        }
        String::new()
    }

    #[test]
    fn remote_path_boundary_checks() {
        assert_eq!(normalize_remote_dir("/媒体库/动漫//"), "/媒体库/动漫");
        assert!(remote_is_under("/媒体库/动漫/86", "/媒体库/动漫"));
        assert!(remote_is_under("/媒体库/动漫", "/媒体库/动漫/"));
        assert!(!remote_is_under("/媒体库/动漫2", "/媒体库/动漫"));
        assert!(!remote_is_under("/媒体库", "/媒体库/动漫"));
        assert!(remote_is_under("/任意目录", "/"));
    }

    #[tokio::test]
    async fn run_dir_rejects_path_outside_source() {
        let target = std::env::temp_dir().join(format!(
            "autofilm-run-dir-boundary-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let client = Arc::new(Client::new("http://127.0.0.1:5244").unwrap());
        let runner = Alist2Strm::new(
            test_config(target),
            test_settings(),
            client,
            "http://127.0.0.1:5244".to_string(),
        );

        let err = runner
            .run_dir("/其它目录")
            .await
            .expect_err("源路径之外的目录必须拒绝");
        assert!(matches!(err, Error::UnsafeRemotePath { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn force_strm_bypasses_existing_pointer() {
        let target = std::env::temp_dir().join(format!(
            "autofilm-force-strm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&target).await.unwrap();

        let mut config = test_config(target.clone());
        config.overwrite = false;
        let client = Arc::new(
            Client::new("http://127.0.0.1:5244")
                .unwrap()
                .with_authentication(Token("token".to_string())),
        );
        let runner = Alist2Strm::new(
            config,
            test_settings(),
            client,
            "http://127.0.0.1:5244".to_string(),
        );
        let mut context = test_context();
        context.process_exts = HashSet::from([".mkv".to_string()]);
        context.force_strm = true;
        let local = target.join("movie.strm");
        fs::write(&local, "http://old.example.com/movie.mkv")
            .await
            .unwrap();

        let decision = runner
            .classify_path(
                &context,
                "/source/movie.mkv",
                &test_object("movie.mkv"),
                &HashSet::new(),
                &mut HashSet::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            decision,
            PathDecision::Process,
            "强制重写不能跳过已存在文件"
        );

        fs::remove_dir_all(&target).await.ok();
    }

    #[tokio::test]
    async fn subtree_cleanup_never_touches_siblings() {
        use std::collections::HashSet as StdHashSet;

        let root = std::env::temp_dir().join(format!(
            "autofilm-subtree-cleanup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("target");
        let subtree = target.join("show").join("sub");
        let sibling = target.join("show").join("other");
        fs::create_dir_all(&subtree).await.unwrap();
        fs::create_dir_all(&sibling).await.unwrap();
        let stale = subtree.join("old.strm");
        let kept = subtree.join("keep.strm");
        let outside = sibling.join("keep.strm");
        for path in [&stale, &kept, &outside] {
            fs::write(path, "old").await.unwrap();
        }

        let mut config = test_config(target.clone());
        config.flatten_mode = false;
        let mut settings = test_settings();
        settings.sync = None;
        let client = Arc::new(Client::new("http://127.0.0.1:5244").unwrap());
        let runner = Alist2Strm::new(
            config,
            settings,
            client,
            "http://127.0.0.1:5244".to_string(),
        );
        let context = test_context();
        let processed: StdHashSet<PathBuf> = StdHashSet::from([kept.clone()]);

        runner
            .cleanup_local_files(&context, processed, &[], &[], &subtree)
            .await
            .unwrap();

        assert!(
            !fs::try_exists(&stale).await.unwrap(),
            "子树内过期文件应删除"
        );
        assert!(fs::try_exists(&kept).await.unwrap(), "已处理文件应保留");
        assert!(
            fs::try_exists(&outside).await.unwrap(),
            "兄弟目录的文件绝不能被子树清理碰到"
        );

        fs::remove_dir_all(&root).await.ok();
    }

    #[tokio::test]
    async fn collect_subtree_recurses_and_maps_relative_paths() {
        use tokio::io::AsyncWriteExt;

        fn listed(name: &str, is_dir: bool) -> serde_json::Value {
            serde_json::json!({
                "name": name,
                "size": 1,
                "is_dir": is_dir,
                "modified": "2024-01-01T00:00:00Z",
                "created": "2024-01-01T00:00:00Z",
                "sign": "",
                "thumb": "",
                "type": if is_dir { 1 } else { 2 },
                "hashinfo": "",
            })
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("应能启动本地桩服务");
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("应收到目录请求");
                let body = read_http_body(&mut socket).await;
                let remote: serde_json::Value =
                    serde_json::from_str(&body).expect("合法 JSON 请求体");
                let content = if remote["path"] == "/source/show" {
                    vec![listed("a.mkv", false), listed("sub", true)]
                } else {
                    vec![listed("b.mkv", false)]
                };
                let total = content.len();
                let payload = serde_json::json!({
                    "code": 200,
                    "message": "success",
                    "data": {
                        "content": content,
                        "total": total,
                        "has_more": false,
                        "readme": "",
                        "header": "",
                        "write": false,
                        "provider": "Local"
                    }
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
        });

        let root = std::env::temp_dir().join(format!(
            "autofilm-subtree-recurse-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("target");
        let mut config = test_config(target.clone());
        config.flatten_mode = false;
        let base = format!("http://{addr}");
        let client = Arc::new(Client::new(&base).unwrap());
        let runner = Alist2Strm::new(config, test_settings(), client, base.clone());

        let mut context = test_context();
        context.client = Arc::new(Client::new(&base).unwrap());
        context.server_url = base;
        context.process_exts = HashSet::from([".mkv".to_string()]);
        context.force_strm = true;

        let context = Arc::new(context);
        let mut processed = HashSet::new();
        let mut bdmv = HashMap::new();
        let mut unscanned = Vec::new();
        let mut time_skipped = Vec::new();
        let mut incomplete = Vec::new();
        let mut dir_times = Vec::new();
        runner
            .collect_and_process_paths(
                context,
                "/source/show",
                &mut processed,
                &mut bdmv,
                &mut unscanned,
                &mut time_skipped,
                &mut incomplete,
                &mut dir_times,
            )
            .await
            .unwrap();
        server.await.unwrap();

        assert!(
            fs::try_exists(target.join("show").join("a.strm"))
                .await
                .unwrap(),
            "当前目录文件应写入映射目录"
        );
        assert!(
            fs::try_exists(target.join("show").join("sub").join("b.strm"))
                .await
                .unwrap(),
            "子目录文件应递归写入，且保留相对层级"
        );
        assert_eq!(unscanned.len(), 0, "不应有扫描失败目录");
        fs::remove_dir_all(&root).await.ok();
    }
}
