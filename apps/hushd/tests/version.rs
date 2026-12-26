mod common;

use common::fresh_directory;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

const VERSION: &str = match option_env!("FORGE_VERSION") {
    Some(version) => version,
    None => "dev",
};

fn hushd(test: &str) -> (Command, std::path::PathBuf) {
    let directory = fresh_directory(test);
    let mut command = Command::new(env!("CARGO_BIN_EXE_hushd"));
    command
        .env_remove("HUSHD_TRUSTED_PROXIES")
        .env("HUSHD_ADDR", "127.0.0.1:0")
        .env("HUSHD_DNS_ADDR", "127.0.0.1:0")
        .env("HUSHD_DATABASE", directory.join("hushd.sqlite3"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    (command, directory)
}

#[test]
fn first_log_line_names_the_version_with_a_valid_config() {
    let (mut command, directory) = hushd("version-valid");
    drop(common::prepare_database(&directory.join("hushd.sqlite3")));
    let mut child = command.spawn().expect("start hushd");
    let mut first = String::new();
    BufReader::new(child.stderr.take().expect("piped stderr"))
        .read_line(&mut first)
        .expect("read first log line");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(directory);
    assert!(
        first.trim_end().ends_with(&format!("hushd {VERSION}")),
        "{first}"
    );
}

#[test]
fn an_invalid_setting_is_named_after_the_version() {
    let settings = [
        ("HUSHD_ADDR", "not-an-address"),
        ("HUSHD_DNS_ADDR", "127.0.0.1:53,nope"),
        ("HUSHD_TRUSTED_PROXIES", "nope"),
    ];
    for (name, value) in settings {
        let (mut command, directory) = hushd("version-invalid");
        let output = command.env(name, value).output().expect("run hushd");
        let _ = std::fs::remove_dir_all(directory);
        assert!(!output.status.success(), "{name}");
        let log = String::from_utf8(output.stderr).expect("utf-8 log");
        let first = log.lines().next().expect("a log line");
        assert!(first.ends_with(&format!("hushd {VERSION}")), "{first}");
        assert!(log.contains(&format!("invalid {name}")), "{log}");
    }
}
