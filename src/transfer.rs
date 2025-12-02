//! 재시도와 선택적 삭제를 포함한 SFTP 전송 워커입니다.
use crate::config::{AppConfig, Mode, RemoteConfig};
use crate::db::{LogEntry, insert_log};
use anyhow::Context;
use chrono::Utc;
use sqlx::sqlite::SqlitePool;
use ssh2::Session;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, watch};
use tokio::time::{Duration, sleep};

/// 안정화된 파일 경로를 받아 SFTP 서버로 전송합니다.
pub async fn run(
    cfg: AppConfig,
    mut file_rx: mpsc::Receiver<PathBuf>,
    db: SqlitePool,
    status_tx: watch::Sender<String>,
) -> anyhow::Result<()> {
    while let Some(path) = file_rx.recv().await {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        let _ = insert_log(
            &db,
            &LogEntry {
                id: None,
                timestamp: Utc::now(),
                event_type: "transfer".into(),
                file_name: file_name.clone(),
                status: "starting".into(),
                message: Some("Begin upload".into()),
            },
        )
        .await;

        match transfer_with_retry(cfg.remote.clone(), cfg.remote_dir.clone(), &path, 3)
            .await
            .context(format!(
                "transfer to {}:{} for {}",
                cfg.remote.host, cfg.remote.port, file_name
            )) {
            Ok(()) => {
                if cfg.mode == Mode::Move {
                    // 업로드 성공 후 Move 모드인 경우 로컬 파일 삭제.
                    if let Err(err) = tokio::fs::remove_file(&path).await {
                        let _ = insert_log(
                            &db,
                            &LogEntry {
                                id: None,
                                timestamp: Utc::now(),
                                event_type: "cleanup".into(),
                                file_name: file_name.clone(),
                                status: "error".into(),
                                message: Some(err.to_string()),
                            },
                        )
                        .await;
                    } else {
                        let _ = insert_log(
                            &db,
                            &LogEntry {
                                id: None,
                                timestamp: Utc::now(),
                                event_type: "cleanup".into(),
                                file_name: file_name.clone(),
                                status: "deleted".into(),
                                message: Some("Removed local file after move".into()),
                            },
                        )
                        .await;
                    }
                }

                let _ = status_tx.send_replace(format!("Uploaded {}", file_name));
                let _ = insert_log(
                    &db,
                    &LogEntry {
                        id: None,
                        timestamp: Utc::now(),
                        event_type: "transfer".into(),
                        file_name: file_name.clone(),
                        status: "success".into(),
                        message: None,
                    },
                )
                .await;
            }
            Err(err) => {
                let detail = format!("{:#}", err);
                let _ = status_tx.send_replace(format!("Upload failed {}: {}", file_name, detail));
                let _ = insert_log(
                    &db,
                    &LogEntry {
                        id: None,
                        timestamp: Utc::now(),
                        event_type: "transfer".into(),
                        file_name: file_name.clone(),
                        status: "error".into(),
                        message: Some(detail),
                    },
                )
                .await;
            }
        }
    }
    Ok(())
}

async fn transfer_with_retry(
    remote: RemoteConfig,
    remote_dir: PathBuf,
    local_path: &Path,
    attempts: usize,
) -> anyhow::Result<()> {
    let mut last_err = None;
    for attempt in 1..=attempts {
        match perform_transfer(remote.clone(), remote_dir.clone(), local_path.to_path_buf()).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err.context(format!(
                    "attempt {}/{} while uploading {:?}",
                    attempt, attempts, local_path
                )));
                sleep(Duration::from_secs(attempt as u64)).await;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Unknown transfer error")))
}

async fn perform_transfer(
    remote: RemoteConfig,
    remote_dir: PathBuf,
    local_path: PathBuf,
) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || {
        // 1) TCP 연결
        let tcp = TcpStream::connect((&*remote.host, remote.port)).with_context(|| {
            format!(
                "Failed to connect to {}:{} (network/port/firewall or host unreachable)",
                remote.host, remote.port
            )
        })?;

        let mut session = Session::new().context("Failed to create SSH session")?;
        session.set_tcp_stream(tcp);
        // 2) SSH 핸드셰이크
        session.handshake().map_err(|err| {
            anyhow::anyhow!(
                "SSH handshake failed against {}:{} (code: {:?}, message: {})",
                remote.host,
                remote.port,
                err.code(),
                err.message()
            )
        })?;

        // 3) 인증 (키 우선, 없으면 패스워드)
        if let Some(key) = remote.key_path.as_ref() {
            session
                .userauth_pubkey_file(&remote.username, None, key, remote.password.as_deref())
                .with_context(|| {
                    format!(
                        "SSH key auth failed for {} using key {}",
                        remote.username,
                        key.display()
                    )
                })?;
        } else if let Some(password) = remote.password.as_ref() {
            session
                .userauth_password(&remote.username, password)
                .with_context(|| {
                    format!(
                        "SSH password auth failed for {} (check credentials)",
                        remote.username
                    )
                })?;
        } else {
            anyhow::bail!("No authentication method provided");
        }

        if !session.authenticated() {
            anyhow::bail!("SSH authentication failed");
        }

        // 4) SFTP 세션에서 파일 생성 후 스트리밍 복사
        let sftp = session.sftp().context("Failed to start SFTP subsystem")?;
        let file_name = local_path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid file name")?;
        let remote_path = build_remote_path(&remote_dir, file_name);

        let mut remote_file = sftp
            .create(remote_path.as_path())
            .with_context(|| format!("Failed to create remote file {}", remote_path.display()))?;
        let mut local_file =
            std::fs::File::open(&local_path).context("Failed to open local file")?;
        std::io::copy(&mut local_file, &mut remote_file)
            .context("Failed to copy file over SFTP")?;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

fn build_remote_path(dir: &Path, file_name: &str) -> PathBuf {
    dir.join(file_name)
}
