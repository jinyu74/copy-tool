//! 설정 로드 → 파일 감시 → SFTP 전송 → TUI 표시까지 이어주는 진입점입니다.
mod config;
mod db;
mod transfer;
mod ui;
mod watcher;

use crate::config::{AppConfig, Cli};
use clap::Parser;
use tokio::sync::{mpsc, watch};
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = AppConfig::load(&cli)?;
    config.validate()?;

    if cli.reset_logs {
        db::reset_logs(&config.db_path).await?;
    }

    // DB 풀, 상태 채널, 파일 큐를 준비합니다.
    let db_pool = db::init_pool(&config.db_path).await?;
    let (file_tx, file_rx) = mpsc::channel(128);
    let (status_tx, status_rx) = watch::channel(String::from("Starting"));

    // 감시 태스크: 파일 생성 이벤트를 디바운스 후 file_tx로 전달.
    let watcher_dir = config.watch_dir.clone();
    let watcher_db = db_pool.clone();
    let watcher_status = status_tx.clone();
    let watcher_handle = tokio::spawn(async move {
        if let Err(err) = watcher::run(watcher_dir, file_tx, watcher_db, watcher_status).await {
            eprintln!("Watcher error: {err:?}");
        }
    });

    // 전송 태스크: 안정화된 파일을 SFTP로 전송하고 필요 시 삭제(Move 모드).
    let transfer_cfg = config.clone();
    let transfer_db = db_pool.clone();
    let transfer_status = status_tx.clone();
    let transfer_handle = tokio::spawn(async move {
        if let Err(err) = transfer::run(transfer_cfg, file_rx, transfer_db, transfer_status).await {
            eprintln!("Transfer error: {err:?}");
        }
    });

    // UI 태스크: 상태 채널과 DB 로그를 실시간으로 표시.
    let ui_cfg = config.clone();
    let ui_db = db_pool.clone();
    let ui_handle = tokio::spawn(async move {
        if let Err(err) = ui::run(ui_cfg, ui_db, status_rx).await {
            eprintln!("UI error: {err:?}");
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = watcher_handle => {},
        _ = transfer_handle => {},
        _ = ui_handle => {},
    }

    Ok(())
}
