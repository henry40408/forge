use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const VERSION: &str = match option_env!("FORGE_VERSION") {
    Some(version) => version,
    None => "dev",
};

fn temp_database(test: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("feedd-version-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create temporary directory");
    directory.join("feedd.sqlite3")
}

#[test]
fn first_log_line_names_the_version_with_a_valid_config() {
    let database = temp_database("valid");
    let mut child = Command::new(env!("CARGO_BIN_EXE_feedd"))
        .env("FEEDD_ADDR", "127.0.0.1:0")
        .env("FEEDD_DATABASE", &database)
        .env_remove("FEEDD_TRUSTED_PROXIES")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start feedd");
    let mut first = String::new();
    BufReader::new(child.stderr.take().expect("piped stderr"))
        .read_line(&mut first)
        .expect("read first log line");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(database.parent().unwrap());
    assert!(
        first.trim_end().ends_with(&format!("feedd {VERSION}")),
        "{first}"
    );
}

#[test]
fn first_log_line_names_the_version_with_an_invalid_config() {
    let database = temp_database("invalid");
    let output = Command::new(env!("CARGO_BIN_EXE_feedd"))
        .env("FEEDD_ADDR", "not-an-address")
        .env("FEEDD_DATABASE", &database)
        .env_remove("FEEDD_TRUSTED_PROXIES")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .expect("run feedd");
    let _ = std::fs::remove_dir_all(database.parent().unwrap());
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("utf-8 log");
    let first = stderr.lines().next().expect("a log line");
    assert!(first.ends_with(&format!("feedd {VERSION}")), "{first}");
    assert!(
        stderr.contains("invalid FEEDD_ADDR: not-an-address"),
        "{stderr}"
    );
}
