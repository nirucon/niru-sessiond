//! The client side of the control socket: `status` and `restart`.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn ask(line: &str) -> Result<String, String> {
    let path = crate::socket_path();
    let mut stream = UnixStream::connect(&path)
        .map_err(|_| "niru-sessiond: not running on this display".to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|e| format!("niru-sessiond: {e}"))?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|e| format!("niru-sessiond: no answer: {e}"))?;
    Ok(reply)
}

pub fn status(json: bool) -> i32 {
    match ask(if json { "status-json" } else { "status" }) {
        Ok(reply) => {
            print!("{reply}");
            0
        }
        Err(e) => {
            if json {
                println!("{{\"running\":false}}");
            } else {
                println!("{}", e.trim_start_matches("niru-sessiond: "));
            }
            1
        }
    }
}

pub fn restart(task: &str) -> i32 {
    match ask(&format!("restart {task}")) {
        Ok(reply) if reply.starts_with("error:") => {
            eprint!("niru-sessiond: {}", reply.trim_start_matches("error: "));
            1
        }
        Ok(reply) => {
            print!("{reply}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
