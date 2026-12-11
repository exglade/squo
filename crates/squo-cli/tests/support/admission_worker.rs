//! Gate real workers so the integration test can observe retained workspaces.
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input).unwrap();
    let ready = PathBuf::from(env::var_os("SQUO_TEST_READY").unwrap());
    fs::write(ready.join(format!("{}.ready", std::process::id())), b"ready").unwrap();
    let release = PathBuf::from(env::var_os("SQUO_TEST_RELEASE").unwrap());
    let started = Instant::now();
    while !release.exists() {
        assert!(started.elapsed() < Duration::from_secs(20), "test did not release worker");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut child = Command::new(env::var_os("SQUO_TEST_REAL_WORKER").unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    std::process::exit(child.wait().unwrap().code().unwrap_or(1));
}
