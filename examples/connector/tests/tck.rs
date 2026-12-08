//! The Dataspace Protocol TCK (v1.0.3) against the connector, in both roles: version document,
//! catalog, contract negotiation and transfer process.
//!
//! Needs Docker, so it is ignored by default: `just tck`, or
//! `cargo test --test tck -- --ignored --nocapture` in `examples/connector`.
//!
//! The connector runs on the host in TCK mode; the TCK image runs in a container that reaches it
//! as `host.docker.internal` and answers its callbacks on a mapped port. The TCK exits 0
//! whatever its tests found, so the test reads its report: `Passed tests: N` with N > 0 and
//! `Failed tests: 0`, then `Test run complete`.

use std::io::Write;
use std::net::TcpListener;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use testcontainers::core::logs::LogFrame;
use testcontainers::core::{Host, IntoContainerPort, WaitFor};
use testcontainers::runners::SyncRunner;
use testcontainers::{GenericImage, ImageExt};

/// The image, pinned by digest: CI and `just tck` run exactly this one.
const IMAGE: &str = "eclipsedataspacetck/dsp-tck-runtime";
const TAG: &str = "1.0.3@sha256:67d38e6d9a4781eb603c1873425bb12005b73b789cd5948a54576a50e31c15db";

/// The connector under test, stopped when the test ends however it ends.
struct Connector(Child);

impl Drop for Connector {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port nobody listens on right now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
#[ignore = "runs the DSP TCK image in Docker: just tck"]
fn the_dsp_tck_passes() {
    let (port, callback) = (free_port(), free_port());
    // Docker Desktop forwards host.docker.internal to the host's loopback; on Linux it is the
    // bridge gateway, which reaches only a socket bound to every interface.
    let listen = if cfg!(target_os = "linux") { "0.0.0.0" } else { "127.0.0.1" };
    let _connector = Connector(
        Command::new(env!("CARGO_BIN_EXE_dataspace-connector-example"))
            .env("DSP_LISTEN", format!("{listen}:{port}"))
            .env("DSP_BASE", format!("http://host.docker.internal:{port}/dsp"))
            .env("DSP_ID", "CONNECTOR_UNDER_TEST")
            .env("DSP_PEERS", "TCK_PARTICIPANT=tck")
            .env("DSP_TCK", "1")
            .spawn()
            .expect("the connector binary"),
    );

    // tck.properties names the connector on localhost:8080 and the TCK on localhost:8083, as
    // for a TCK run by hand; here the TCK reaches the host by name, and its port is mapped.
    let config = include_str!("../tck.properties")
        .replace("http://localhost:8080", &format!("http://host.docker.internal:{port}"))
        .replace("http://localhost:8083", &format!("http://localhost:{callback}"));

    let report = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&report);
    let tck = GenericImage::new(IMAGE, TAG)
        .with_wait_for(WaitFor::message_on_stdout("Test run complete"))
        .with_copy_to("/etc/tck/config.properties", config.into_bytes())
        .with_host("host.docker.internal", Host::HostGateway)
        .with_mapped_port(callback, 8083.tcp())
        .with_startup_timeout(Duration::from_secs(900))
        .with_log_consumer(move |frame: &LogFrame| {
            let text = String::from_utf8_lossy(frame.bytes());
            print!("{text}");
            let _ = std::io::stdout().flush();
            sink.lock().unwrap().push_str(&text);
        })
        .start()
        .expect("the TCK ran to the end of its report");
    drop(tck);

    let report = report.lock().unwrap();
    let count = |label: &str| -> Option<u32> {
        let (_, n) = report.lines().find_map(|l| l.split_once(label))?;
        n.trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    };
    let (passed, failed) = (count("Passed tests:"), count("Failed tests:"));
    assert!(passed.is_some_and(|n| n > 0), "the TCK ran no test: see its report above");
    assert_eq!(failed, Some(0), "the TCK found failures: see its report above");
}
