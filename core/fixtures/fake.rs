// Test-only helper. Never calls a driver or opens a real drawing.
use std::{env, fs, path::PathBuf};
fn main() {
    let args: Vec<_> = env::args_os().collect();
    assert_eq!(args.len(), 5);
    assert_eq!(args[1], "/i");
    assert_eq!(args[3], "/s");
    let script = PathBuf::from(&args[4]);
    let marker = script.with_extension("ok");
    let data = fs::read(&script).unwrap();
    assert!(String::from_utf8_lossy(&data).contains("/plot.ok"));
    match fs::read_to_string(&args[2]).unwrap().as_str() {
        "ok" => fs::write(marker, "OK\r\n").unwrap(),
        "fail" => fs::write(marker, "FAIL").unwrap(),
        "missing" => (),
        "exit" => {
            fs::write(marker, "OK").unwrap();
            std::process::exit(1)
        }
        _ => std::thread::sleep(std::time::Duration::from_secs(12)),
    }
}
