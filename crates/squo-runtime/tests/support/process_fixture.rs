//! Standard-library-only process tree used by the runtime's containment tests.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("leaf") => {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(windows)]
            { use std::os::windows::fs::OpenOptionsExt; options.share_mode(0); }
            let mut stage = options.open(std::env::var_os("SQUO_STAGE").unwrap()).unwrap();
            stage.write_all(&[1]).unwrap();
            stage.flush().unwrap();
            let pid_path = std::env::var("SQUO_PID_FILE").unwrap();
            fs::write(format!("{pid_path}.tmp"), std::process::id().to_string()).unwrap();
            fs::rename(format!("{pid_path}.tmp"), pid_path).unwrap();
            sleep(Duration::from_secs(60));
        }
        Some("branch") => {
            let _child = Command::new(std::env::current_exe().unwrap()).arg("leaf")
                .stdin(Stdio::null()).spawn().unwrap();
            sleep(Duration::from_secs(60));
        }
        _ => {
            let mode = std::env::var("SQUO_MODE").unwrap();
            if mode != "blocked-input" { let mut request = String::new(); std::io::stdin().read_to_string(&mut request).unwrap(); }
            let _child = Command::new(std::env::current_exe().unwrap()).arg("branch")
                .stdin(Stdio::null()).spawn().unwrap();
            let finish = std::path::PathBuf::from(std::env::var_os("SQUO_FINISH_FILE").unwrap());
            while !finish.exists() { sleep(Duration::from_millis(10)); }
            if mode == "blocked-input" { sleep(Duration::from_secs(60)); return; }
            println!("{}", std::env::var("SQUO_STARTED").unwrap());
            println!("{}", std::env::var(if mode == "failed" { "SQUO_FAILED" } else { "SQUO_COMPLETED" }).unwrap());
            std::io::stdout().flush().unwrap();
            if mode == "complete-hang" { sleep(Duration::from_secs(60)); }
        }
    }
}
