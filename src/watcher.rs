//! 업로드 전에 파일 쓰기가 끝났는지 디바운스로 확인하는 감시기입니다.
use crate::db::{LogEntry, insert_log};
use chrono::Utc;
use notify::event::{CreateKind, EventKind};
use notify::{Config as NotifyConfig, RecommendedWatcher, RecursiveMode, Watcher};
use sqlx::sqlite::SqlitePool;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, watch};
use tokio::time::{Duration, sleep};

/// Start watching the directory and push stable files onto the channel.
pub async fn run(
    watch_dir: PathBuf,
    ready_tx: mpsc::Sender<PathBuf>,
    db: SqlitePool,
    status_tx: watch::Sender<String>,
) -> anyhow::Result<()> {
    // 동일 파일 중복 이벤트를 방지하기 위해 기록.
    let seen: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    let (event_tx, mut event_rx) = mpsc::channel(128);

    // notify는 내부적으로 블로킹 스레드를 사용하므로, 채널로 비동기 런타임에 전달합니다.
    let mut watcher = RecommendedWatcher::new(
        move |res| {
            let _ = event_tx.blocking_send(res);
        },
        NotifyConfig::default(),
    )?;
    watcher.watch(&watch_dir, RecursiveMode::Recursive)?;
    let _ = status_tx.send_replace(format!("Watching {}", watch_dir.display()));

    while let Some(res) = event_rx.recv().await {
        match res {
            Ok(event) => {
                if !matches!(event.kind, EventKind::Create(CreateKind::File)) {
                    continue;
                }
                let Some(path) = event.paths.first().cloned() else {
                    continue;
                };

                let ready_tx = ready_tx.clone();
                let db = db.clone();
                let status_tx = status_tx.clone();
                let seen = seen.clone();
                // 각 이벤트를 별도 태스크로 처리해 감시 루프가 막히지 않도록 한다.
                tokio::spawn(async move {
                    if record_seen(&seen, &path).await.is_err() {
                        return;
                    }
                    let _ = insert_log(
                        &db,
                        &LogEntry {
                            id: None,
                            timestamp: Utc::now(),
                            event_type: "detected".into(),
                            file_name: path.display().to_string(),
                            status: "pending".into(),
                            message: Some("Create event detected".into()),
                        },
                    )
                    .await;

                    match wait_for_stable(&path, Duration::from_millis(500), 3, 30).await {
                        Ok(StableState::Ready) => {
                            // 크기 변화가 멈춘 파일만 전송 큐에 추가.
                            let _ = status_tx.send_replace(format!(
                                "Ready: {}",
                                path.file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or_default()
                            ));
                            let _ = ready_tx.send(path.clone()).await;
                        }
                        Ok(StableState::Missing) => {
                            // Move 모드 등으로 파일이 사라진 경우.
                            let _ = insert_log(
                                &db,
                                &LogEntry {
                                    id: None,
                                    timestamp: Utc::now(),
                                    event_type: "debounce".into(),
                                    file_name: path.display().to_string(),
                                    status: "skipped".into(),
                                    message: Some(
                                        "File disappeared before stabilization (likely moved/deleted)"
                                            .into(),
                                    ),
                                },
                            )
                            .await;
                        }
                        Ok(StableState::Unstable) => {
                            let _ = insert_log(
                                &db,
                                &LogEntry {
                                    id: None,
                                    timestamp: Utc::now(),
                                    event_type: "debounce".into(),
                                    file_name: path.display().to_string(),
                                    status: "skipped".into(),
                                    message: Some("File never stabilized".into()),
                                },
                            )
                            .await;
                        }
                        Err(err) => {
                            let _ = insert_log(
                                &db,
                                &LogEntry {
                                    id: None,
                                    timestamp: Utc::now(),
                                    event_type: "debounce".into(),
                                    file_name: path.display().to_string(),
                                    status: "error".into(),
                                    message: Some(err.to_string()),
                                },
                            )
                            .await;
                        }
                    }
                    clear_seen(&seen, &path).await;
                });
            }
            Err(err) => {
                let _ = insert_log(
                    &db,
                    &LogEntry {
                        id: None,
                        timestamp: Utc::now(),
                        event_type: "watcher".into(),
                        file_name: "".into(),
                        status: "error".into(),
                        message: Some(err.to_string()),
                    },
                )
                .await;
            }
        }
    }

    Ok(())
}

async fn record_seen(seen: &Arc<Mutex<HashSet<PathBuf>>>, path: &Path) -> anyhow::Result<()> {
    let mut guard = seen.lock().await;
    if guard.contains(path) {
        anyhow::bail!("Duplicate create event ignored");
    }
    guard.insert(path.to_path_buf());
    Ok(())
}

async fn clear_seen(seen: &Arc<Mutex<HashSet<PathBuf>>>, path: &Path) {
    let mut guard = seen.lock().await;
    guard.remove(path);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StableState {
    Ready,
    Missing,
    Unstable,
}

/// 파일 크기가 `stable_checks`회 연속 동일할 때까지 대기합니다.
/// 디바운스 중 사라지면 Missing을 반환합니다(예: 이동/삭제).
async fn wait_for_stable(
    path: &Path,
    interval: Duration,
    stable_checks: usize,
    max_attempts: usize,
) -> anyhow::Result<StableState> {
    let mut previous = None;
    let mut stable_count = 0usize;

    for _ in 0..max_attempts {
        let meta = match tokio::fs::metadata(path).await {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StableState::Missing);
            }
            Err(err) => return Err(err.into()),
        };
        let size = meta.len();
        if Some(size) == previous {
            stable_count += 1;
        } else {
            stable_count = 0;
        }
        previous = Some(size);

        if stable_count >= stable_checks {
            return Ok(StableState::Ready);
        }
        sleep(interval).await;
    }
    Ok(StableState::Unstable)
}
