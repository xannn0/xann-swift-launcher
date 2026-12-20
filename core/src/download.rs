//! Parallel, resumable-by-skip downloader with streaming SHA-1 verification.
use crate::manifest::Artifact;
use crate::{Error, Result};
use futures_util::StreamExt;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;

#[derive(Debug, Clone)]
pub struct Job {
    pub url: String,
    pub sha1: String,
    pub dest: PathBuf,
    pub size: u64,
}
impl Job {
    pub fn from_artifact(a: &Artifact, root: &Path, fallback_rel: &str) -> Self {
        let rel = if a.path.is_empty() { fallback_rel } else { &a.path };
        Job { url: a.url.clone(), sha1: a.sha1.clone(), dest: root.join(rel), size: a.size }
    }
}

#[derive(Default)]
pub struct Progress {
    pub done_bytes: AtomicU64,
    pub done_files: AtomicU64,
    pub skipped_files: AtomicU64,
}

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .pool_max_idle_per_host(32)
        .tcp_nodelay(true)
        .http2_adaptive_window(true)
        .connect_timeout(std::time::Duration::from_secs(10))
        .user_agent("swift-mobile-core/0.1")
        .build()?)
}

/// True when the file exists, has the right size (if known) and matching SHA-1.
async fn already_valid(job: &Job) -> bool {
    let Ok(meta) = tokio::fs::metadata(&job.dest).await else { return false };
    if job.size != 0 && meta.len() != job.size {
        return false;
    }
    let dest = job.dest.clone();
    let want = job.sha1.clone();
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let Ok(mut f) = std::fs::File::open(&dest) else { return false };
        let mut h = Sha1::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(_) => return false,
            }
        }
        hex::encode(h.finalize()).eq_ignore_ascii_case(&want)
    })
    .await
    .unwrap_or(false)
}

async fn fetch_one(c: &reqwest::Client, job: &Job, prog: &Progress) -> Result<()> {
    if already_valid(job).await {
        prog.skipped_files.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    if let Some(parent) = job.dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = job.dest.with_extension("part");
    let mut last_err = None;
    for attempt in 0..3u32 {
        match try_download(c, job, &tmp, prog).await {
            Ok(()) => {
                tokio::fs::rename(&tmp, &job.dest).await?;
                prog.done_files.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                last_err = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(250 << attempt)).await;
            }
        }
    }
    Err(last_err.unwrap())
}

async fn try_download(c: &reqwest::Client, job: &Job, tmp: &Path, prog: &Progress) -> Result<()> {
    let resp = c.get(&job.url).send().await?.error_for_status()?;
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(tmp).await?;
    let mut hasher = Sha1::new();
    let mut counted = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        counted += chunk.len() as u64;
        prog.done_bytes.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    file.flush().await?;
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&job.sha1) {
        prog.done_bytes.fetch_sub(counted, Ordering::Relaxed);
        return Err(Error::Checksum {
            path: job.dest.display().to_string(),
            expected: job.sha1.clone(),
            actual,
        });
    }
    Ok(())
}

/// Download all jobs with bounded concurrency. Scales with CPU for hashing
/// but is mostly network-bound, so default to 16 in flight.
pub async fn download_all(jobs: Vec<Job>, concurrency: usize, prog: Arc<Progress>) -> Result<()> {
    let c = client()?;
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut set = tokio::task::JoinSet::new();
    for job in jobs {
        let c = c.clone();
        let sem = sem.clone();
        let prog = prog.clone();
        set.spawn(async move {
            let _p = sem.acquire_owned().await.expect("semaphore closed");
            fetch_one(&c, &job, &prog).await
        });
    }
    let mut first_err = None;
    while let Some(r) = set.join_next().await {
        if let Err(e) = r?.map_err(|e| e) {
            if first_err.is_none() {
                first_err = Some(e);
                set.abort_all();
            }
        }
    }
    first_err.map_or(Ok(()), Err)
}

pub async fn fetch_json_bytes(c: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    Ok(c.get(url).send().await?.error_for_status()?.bytes().await?.to_vec())
}
