# dev-copy-tool-gpt

멀티플랫폼(Windows/macOS/Linux)에서 특정 폴더를 감시하고, 생성된 파일을 SFTP로 업로드하는 비동기 데몬입니다. 파일이 완전히 기록된 뒤에만 전송하며, 모든 이벤트를 SQLite DB에 기록하고, ratatui 기반 TUI로 실시간 상태를 보여줍니다.

## 특징
- `notify`로 파일 생성 감시 + 파일 크기 안정화(디바운스) 확인 후만 업로드
- `ssh2` SFTP 전송, 재시도 포함 / Copy 또는 Move 모드 지원
- `sqlx` + SQLite 로깅 (감지, 업로드 시작/성공/실패, 삭제 등)
- `ratatui` TUI: 상단 상태/설정, 하단 최근 로그 스트림
- `tokio` 멀티스레드 런타임으로 감시/전송/UI 비동기 처리

## 요구 사항
- Rust 1.76+ (edition 2024)
- SFTP 대상 서버 접근 권한 (패스워드 또는 키 기반)
- SQLite는 `sqlx`의 러스트 내장 러ntime를 사용 (별도 설치 불필요)

## 구성 파일
`config.toml` 예시:
```toml
watch_dir = "/path/to/watch"      # 감시할 로컬 폴더
remote_dir = "/remote/target"     # 원격 업로드 위치
db_path = "logs.db"               # 로그 DB 파일
mode = "copy"                     # copy | move (move는 업로드 후 로컬 삭제)

[remote]
host = "example.com"
port = 22
username = "user"
# password 또는 key_path 둘 중 하나 제공
password = "changeme"
key_path = "/home/user/.ssh/id_rsa"
```

## 빌드 & 실행
```bash
cargo build
cargo run -- --config config.toml
# 추가 옵션:
#   --watch-dir /custom/path
#   --mode copy|move
#   --reset-logs (시작 전에 SQLite 로그 파일 삭제)
```

## 사용 방법
- 프로그램을 실행하면:
  - 상단: 감시 폴더, 원격 정보, 모드, 마지막 상태 메시지 표시
  - 하단: DB에서 가져온 최근 로그 목록
- 종료: 터미널에서 `q` 또는 `Esc`, 혹은 `Ctrl+C`

## 주요 동작 흐름
1. `notify`가 파일 생성 이벤트 수신
2. 파일 크기를 500ms 간격으로 확인, 동일 크기 3회 연속이면 “안정화”로 간주 (최대 30회 시도)
3. 전송 큐에 넣고 SFTP 업로드 시도 (최대 3회 재시도, 지수형은 아님; 1s, 2s, 3s 대기)
4. Move 모드일 경우 업로드 성공 후 로컬 파일 삭제
5. 모든 단계는 SQLite에 로그로 저장되고 TUI에 표시

## 로그 스키마
`logs` 테이블: `id`, `timestamp`, `event_type`, `file_name`, `status`, `message`

## 트러블슈팅
- 인증 오류: `password` 또는 `key_path` 설정을 확인하세요.
- 경로 오류: `watch_dir`/`remote_dir` 존재 여부 및 권한 확인.
- 빌드 실패: `cargo clean && cargo check` 실행 후 다시 시도. OpenSSL 필요 시 OS 패키지 설치가 필요할 수 있습니다.

## 주의 사항
- 대용량 파일은 “크기 안정화”가 끝나야 전송합니다. 기본 간격/횟수는 코드(`watcher.rs`)에서 조정 가능합니다.
- Move 모드는 업로드 성공 시에만 삭제합니다. 실패 시 파일은 남습니다.

## 라이선스
내부 개발용 예시 코드로 별도 라이선스를 명시하지 않았습니다. 필요 시 프로젝트 정책에 맞게 추가하세요.
