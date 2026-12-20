//! `crab-worker check`, as run from a PHP app's folder. No broker needed, except where ignored.

use std::path::{Path, PathBuf};
use std::process::Command;

struct App(PathBuf);

impl App {
    /// A folder that looks like a Symfony (`bin/console`) or Laravel (`artisan`) app.
    fn new(name: &str, marker: &str, env: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("check-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(marker).parent().unwrap()).unwrap();
        std::fs::write(dir.join(marker), "").unwrap();
        std::fs::write(dir.join(".env"), env).unwrap();
        Self(dir)
    }

    fn check(&self) -> (i32, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_crab-worker"))
            .arg("check")
            .current_dir(&self.0)
            .env_clear()
            .output()
            .unwrap();
        (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap())
    }
}

#[test]
fn says_how_to_set_the_dsn() {
    let (code, output) = App::new("symfony-empty", "bin/console", "APP_ENV=dev\n").check();

    assert_eq!(code, 78, "{output}");
    assert!(
        output.contains("FAIL  queue         CRAB_WORKER_DSN is not set"),
        "{output}"
    );
    assert!(output.contains("messenger.yaml"), "{output}");

    let (code, output) = App::new("laravel-empty", "artisan", "APP_NAME=Shop\n").check();

    assert_eq!(code, 78, "{output}");
    assert!(output.contains("laravel://?queue=rust"), "{output}");
}

#[test]
fn refuses_the_dsn_of_the_other_framework() {
    let (code, output) = App::new("mixed", "artisan", "CRAB_WORKER_DSN=redis://localhost/rust\n").check();

    assert_eq!(code, 78, "{output}");
    assert!(output.contains("a Symfony DSN, in a Laravel app"), "{output}");
}

#[test]
fn reports_every_problem_at_once_without_passwords() {
    let app = App::new(
        "broken",
        "bin/console",
        "CRAB_WORKER_DSN=redis://:s3cret@127.0.0.1:1/rust\nDATABASE_URL=postgresql://app:s3cret@127.0.0.1:1/app\n\
         CRAB_WORKER_MAX_RETRIES=many\n",
    );
    std::fs::create_dir_all(app.0.join("config/packages")).unwrap();
    std::fs::write(
        app.0.join("config/packages/messenger.yaml"),
        "dsn: '%env(CRAB_WORKER_DSN)%'\n# serializer: messenger.transport.symfony_serializer\n",
    )
    .unwrap();

    let (code, output) = app.check();

    assert_eq!(code, 69, "{output}");
    for expected in [
        "FAIL  queue",
        "warn  messenger",
        "FAIL  retries",
        "FAIL  database",
        "3 problem(s)",
    ] {
        assert!(output.contains(expected), "no `{expected}` in:\n{output}");
    }
    assert!(!output.contains("s3cret"), "{output}");
}

#[test]
#[ignore = "needs Redis: docker compose up -d"]
fn finds_messages_written_by_phps_own_serializer() {
    let stream = format!("check_{}", std::process::id());
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let mut redis = redis::Client::open(url.as_str()).unwrap().get_connection().unwrap();
    let message = r#"{"body":"O:36:\"Symfony\\Component\\Messenger\\Envelope\":0:{}","headers":[]}"#;
    let _: String = redis::cmd("XADD")
        .arg(&[&stream, "*", "message", message])
        .query(&mut redis)
        .unwrap();

    let (code, output) = App::new(
        "php-serializer",
        "bin/console",
        &format!("CRAB_WORKER_DSN={url}/{stream}\n"),
    )
    .check();
    let _: i64 = redis::cmd("DEL").arg(&stream).query(&mut redis).unwrap();

    assert_eq!(code, 65, "{output}");
    assert!(output.contains("messenger.transport.symfony_serializer"), "{output}");
}
