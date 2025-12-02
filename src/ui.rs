//! ratatui 기반 TUI로 상태와 최근 로그를 표시합니다.
use crate::config::{AppConfig, Mode};
use crate::db::{LogEntry, fetch_recent_logs};
use chrono::Local;
use crossterm::event::{self, Event, KeyCode};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};
use sqlx::sqlite::SqlitePool;
use std::io;
use tokio::sync::watch;
use tokio::time::{Duration, sleep};

pub async fn run(
    cfg: AppConfig,
    db: SqlitePool,
    status_rx: watch::Receiver<String>,
) -> anyhow::Result<()> {
    // 별도 스레드(터미널)로 전환하고 raw 모드로 UI 제어.
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = ratatui::Terminal::new(backend)?;
    terminal.clear()?;

    let res = ui_loop(&mut terminal, cfg, db, status_rx).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
}

async fn ui_loop(
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<io::Stdout>>,
    cfg: AppConfig,
    db: SqlitePool,
    status_rx: watch::Receiver<String>,
) -> anyhow::Result<()> {
    let tick_rate = Duration::from_millis(500);

    loop {
        // 입력 폴링: q 또는 Esc로 종료.
        if event::poll(Duration::from_millis(10))? {
            if let Event::Key(key) = event::read()? {
                if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    break;
                }
            }
        }

        // 최신 로그와 상태를 가져와 그리기.
        let logs = fetch_recent_logs(&db, 200).await.unwrap_or_default();
        let status_line = status_rx.borrow().clone();

        terminal.draw(|f| draw_ui(f, &cfg, &logs, &status_line))?;
        sleep(tick_rate).await;
    }
    Ok(())
}

fn draw_ui(f: &mut ratatui::Frame<'_>, cfg: &AppConfig, logs: &[LogEntry], status_line: &str) {
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Length(6), Constraint::Min(3)])
        .split(f.size());

    let status_block = Block::default().title("Status").borders(Borders::ALL);
    let status_text = vec![
        Line::from(format!("Watch: {}", cfg.watch_dir.display())),
        Line::from(format!(
            "Remote: {}@{}:{} -> {}",
            cfg.remote.username,
            cfg.remote.host,
            cfg.remote.port,
            cfg.remote_dir.display()
        )),
        Line::from(format!("Mode: {}", mode_text(cfg.mode))),
        Line::from(format!("Now: {}", Local::now().format("%Y-%m-%d %H:%M:%S"))),
        Line::from(format!("Last: {}", status_line)),
    ];
    let status_para = Paragraph::new(status_text)
        .block(status_block)
        .wrap(Wrap { trim: true });
    f.render_widget(status_para, layout[0]);

    let items: Vec<ListItem> = logs
        .iter()
        .map(|log| {
            let id = log.id.unwrap_or_default();
            let line = format!(
                "#{:04} [{}] {} {} {} {}",
                id,
                log.timestamp.format("%H:%M:%S"),
                log.event_type,
                log.file_name,
                log.status,
                log.message.clone().unwrap_or_default()
            );
            ListItem::new(Line::from(line))
        })
        .collect();
    let logs_list = List::new(items).block(
        Block::default()
            .title("Logs (q to quit)")
            .borders(Borders::ALL),
    );
    f.render_widget(logs_list, layout[1]);
}

fn mode_text(mode: Mode) -> &'static str {
    match mode {
        Mode::Copy => "Copy",
        Mode::Move => "Move",
    }
}
