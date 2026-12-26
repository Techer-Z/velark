//! Real adapters, on Linux only and only when asked, since it needs `sudo` without a password:
//! `VELARK_LAN_NETNS=1 cargo test -p velark-lan --test netns -- --nocapture`
#![cfg(target_os = "linux")]

#[test]
fn two_namespaces_with_real_adapters() {
    if std::env::var_os("VELARK_LAN_NETNS").is_none() {
        eprintln!("skipped: set VELARK_LAN_NETNS=1 to run it");
        return;
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netns.sh");
    let done = std::process::Command::new("sudo")
        .args(["-n", "bash", script, env!("CARGO_BIN_EXE_velark-lan")])
        .status()
        .expect("sudo and bash");
    assert!(done.success());
}
