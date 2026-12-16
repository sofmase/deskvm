//! Drives the virtual trackpad (src/trackpad.rs) from stdin, for checking what libinput and
//! apps make of it without a Mac: `cargo run --release --example trackpad_replay < swipe.txt`.
//! Lines: `DX DY PHASE MOMENTUM` (one Mac scroll event, NSEventPhase bits), `s MICROS` (sleep),
//! `#` comments. Needs write access to /dev/uinput.
#[path = "../src/trackpad.rs"]
#[allow(dead_code)]
mod trackpad;

use std::io::BufRead;

fn main() {
    let Some(pad) = trackpad::Trackpad::start(true, || {}) else { std::process::exit(1) };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !pad.ready() {
        if std::time::Instant::now() > until {
            eprintln!("trackpad_replay: the virtual trackpad never became ready");
            std::process::exit(1);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    eprintln!("trackpad_replay: ready");
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            ["s", us] => std::thread::sleep(std::time::Duration::from_micros(us.parse().unwrap())),
            [dx, dy, phase, momentum] if !dx.starts_with('#') => pad.send(trackpad::Cmd::Scroll { elsewhere: false,
                dx: dx.parse().unwrap(),
                dy: dy.parse().unwrap(),
                phase: phase.parse().unwrap(),
                momentum: momentum.parse().unwrap(),
            }),
            _ => {}
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
}
