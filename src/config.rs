//! 설정 파일을 파싱하고 CLI 인자로 덮어쓰기를 처리합니다.
use anyhow::Context;
use clap::{Parser, ValueEnum};
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;

/// Operating mode for file handling after upload.
#[derive(Debug, Clone, Copy, Deserialize, ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Copy,
    Move,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteConfig {
    /// SFTP 서버 주소
    pub host: String,
    /// SSH 포트 (기본 22)
    pub port: u16,
    /// 로그인 사용자
    pub username: String,
    /// 패스워드 (키 인증을 쓰면 None)
    pub password: Option<String>,
    /// 개인키 경로 (패스워드를 쓰면 None)
    pub key_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    /// 감시할 로컬 폴더
    pub watch_dir: PathBuf,
    /// 업로드 대상 원격 폴더
    pub remote_dir: PathBuf,
    /// 원격 서버 설정
    pub remote: RemoteConfig,
    /// SQLite 로그 파일 경로
    #[serde(default = "default_db_path")]
    pub db_path: PathBuf,
    /// Copy(보관) 또는 Move(삭제) 모드
    #[serde(default = "default_mode")]
    pub mode: Mode,
}

fn default_db_path() -> PathBuf {
    PathBuf::from("logs.db")
}

fn default_mode() -> Mode {
    Mode::Copy
}

#[derive(Parser, Debug)]
#[command(
    version,
    about = "Watch a folder and SFTP new files to a remote server."
)]
pub struct Cli {
    /// Path to a TOML configuration file.
    #[arg(short, long, default_value = "config.toml")]
    pub config: PathBuf,
    /// Override watch directory from config.
    #[arg(long)]
    pub watch_dir: Option<PathBuf>,
    /// Override mode from config.
    #[arg(long, value_enum)]
    pub mode: Option<Mode>,
    /// Reset SQLite log file before starting.
    #[arg(long, default_value_t = false)]
    pub reset_logs: bool,
}

impl AppConfig {
    /// TOML을 로드하고 CLI 인자 덮어쓰기를 적용합니다.
    pub fn load(cli: &Cli) -> anyhow::Result<Self> {
        let raw = fs::read_to_string(&cli.config)
            .with_context(|| format!("Failed to read config file at {}", cli.config.display()))?;
        let mut cfg: AppConfig = toml::from_str(&raw)
            .with_context(|| format!("Failed to parse config file at {}", cli.config.display()))?;

        // 상대 경로는 설정 파일 위치를 기준으로 절대 경로로 변환해 예측 가능성을 높입니다.
        if cfg.db_path.is_relative() {
            if let Some(parent) = cli.config.parent() {
                cfg.db_path = parent.join(&cfg.db_path);
            }
        }
        if cfg.watch_dir.is_relative() {
            if let Some(parent) = cli.config.parent() {
                cfg.watch_dir = parent.join(&cfg.watch_dir);
            }
        }
        if cfg.remote_dir.is_relative() {
            if let Some(parent) = cli.config.parent() {
                cfg.remote_dir = parent.join(&cfg.remote_dir);
            }
        }

        if let Some(dir) = &cli.watch_dir {
            cfg.watch_dir = dir.clone();
        }
        if let Some(mode) = cli.mode {
            cfg.mode = mode;
        }
        Ok(cfg)
    }

    /// 시작 전에 입력 경로를 검증합니다.
    pub fn validate(&self) -> anyhow::Result<()> {
        if !self.watch_dir.exists() {
            anyhow::bail!(
                "Watch directory does not exist: {}",
                self.watch_dir.display()
            );
        }
        Ok(())
    }
}
