//! Measurements, not assertions about speed (those would fail on a busy
//! machine), apart from a few generous limits that catch a regression of an
//! order of magnitude. Run them on their own, optimised:
//!
//!     cargo test --release --test perf -- --ignored --nocapture --test-threads=1

mod common;
use common::*;
use plucky::term::Watcher;
use std::time::{Duration, Instant};

fn mb(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Compiler-like output: paths, numbers, mostly ASCII.
fn plain(size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + 200);
    let mut i = 0usize;
    while v.len() < size {
        i += 1;
        v.extend_from_slice(
            format!("src/module_{}/file_{}.rs:{}:{}: warning: unused variable `value_{}`\r\n", i % 37, i % 211, i % 4000, i % 80, i).as_bytes(),
        );
    }
    v
}

/// `ls --color -l`-like output: several colour changes per line.
fn coloured(size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + 200);
    let mut i = 0usize;
    while v.len() < size {
        i += 1;
        v.extend_from_slice(
            format!(
                "\x1b[0m-rw-r--r--  1 sam  staff  \x1b[38;5;244m{:>8}\x1b[0m Dec 20 10:{:02} \x1b[1;34mdir_{}\x1b[0m/\x1b[32mfile_{}.txt\x1b[0m\r\n",
                i * 7919 % 1_000_000,
                i % 60,
                i % 97,
                i
            )
            .as_bytes(),
        );
    }
    v
}

/// Wide characters, accents and box drawing.
fn unicode(size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + 200);
    let mut i = 0usize;
    while v.len() < size {
        i += 1;
        v.extend_from_slice(format!("│ 日本語のテキスト {i} │ été cafe\u{301} naïve │ 🙂 ──────── │\r\n").as_bytes());
    }
    v
}

/// A program redrawing one line: carriage returns and erases, no scrolling.
fn progress(size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + 200);
    let mut i = 0usize;
    while v.len() < size {
        i += 1;
        v.extend_from_slice(format!("\r\x1b[K[{:>3}%] building target {} of 5000 ########", i % 101, i % 5000).as_bytes());
    }
    v
}

#[test]
#[ignore]
fn model_throughput() {
    println!("\nmodel alone (one core), 80x24 window, 50,000 rows of history:");
    for (name, data) in [
        ("plain text", plain(64 << 20)),
        ("coloured listing", coloured(64 << 20)),
        ("wide and accented", unicode(64 << 20)),
        ("progress line", progress(64 << 20)),
    ] {
        let mut best = f64::MAX;
        for _ in 0..3 {
            let mut r = Watcher::new(24, 80, 50_000);
            let start = Instant::now();
            for chunk in data.chunks(64 * 1024) {
                r.feed(chunk);
            }
            best = best.min(start.elapsed().as_secs_f64());
        }
        let rate = mb(data.len()) / best;
        println!("  {name:<20} {rate:>7.0} MB/s");
        assert!(rate > 20.0, "{name}: {rate} MB/s");
    }
}

fn flood(cmd: &[&str]) -> (usize, f64) {
    let mut p = Pty::spawn(cmd, &[], 50, 200);
    let start = Instant::now();
    p.out.reserve(1 << 20);
    let mut total = 0;
    loop {
        match p.read_some(1000) {
            None => break,
            Some(n) => {
                total += n;
                p.out.clear();
                if n == 0 && p.try_wait().is_some() {
                    break;
                }
            }
        }
    }
    let secs = start.elapsed().as_secs_f64();
    p.finish();
    (total, secs)
}

#[test]
#[ignore]
fn throughput_through_the_watcher() {
    let dir = scratch("perf");
    println!("\n`cat` of 256 MB to a reader that discards it at once (faster than any terminal):");
    for (name, data) in [("plain text", plain(256 << 20)), ("coloured listing", coloured(256 << 20))] {
        let file = dir.join("data");
        std::fs::write(&file, &data).unwrap();
        let f = file.to_str().unwrap();
        let mut direct = f64::MAX;
        let mut through = f64::MAX;
        let mut size = 0;
        for _ in 0..3 {
            let (n, t) = flood(&["cat", f]);
            size = n;
            direct = direct.min(t);
            let (n2, t) = flood(&[PLUCKY, "watch", "--", "cat", f]);
            // The kernel's doubled carriage returns make the counts differ a little.
            assert!(n2.abs_diff(n) < n / 1000, "{n} bytes direct, {n2} through the watcher");
            through = through.min(t);
        }
        println!(
            "  {name:<20} direct {:>6.0} MB/s   watched {:>6.0} MB/s   ({:+.0}% time)",
            mb(size) / direct,
            mb(size) / through,
            (through / direct - 1.0) * 100.0
        );
        assert!(through < direct * 20.0);
    }
}

fn round_trips(cmd: &[&str], count: usize) -> Vec<Duration> {
    let mut p = Pty::spawn(cmd, &[], 24, 80);
    p.expect("go");
    std::thread::sleep(Duration::from_millis(100));
    while p.read_some(10) != Some(0) {}
    let mut times = Vec::with_capacity(count);
    let mut buf = [0u8; 64];
    for i in 0..count {
        let byte = [b'a' + (i % 26) as u8];
        let start = Instant::now();
        p.send_bytes(&byte);
        loop {
            let n = unsafe { libc::read(p.master, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                break;
            }
            std::hint::spin_loop();
        }
        times.push(start.elapsed());
    }
    times.sort();
    times
}

#[test]
#[ignore]
fn keystroke_latency() {
    // One byte to a program that writes it straight back: the time a key
    // press takes to come back as an echo, less the terminal's own drawing.
    let echo = "stty raw -echo; echo go; exec cat";
    let direct = round_trips(&["sh", "-c", echo], 5000);
    let through = round_trips(&[PLUCKY, "watch", "--", "sh", "-c", echo], 5000);
    let show = |name: &str, t: &[Duration]| {
        println!(
            "  {name:<10} median {:>6.1} µs   99th percentile {:>6.1} µs",
            t[t.len() / 2].as_secs_f64() * 1e6,
            t[t.len() * 99 / 100].as_secs_f64() * 1e6
        );
    };
    println!("\nkey press to echo, 5,000 round trips:");
    show("direct", &direct);
    show("watched", &through);
    assert!(through[through.len() / 2] < Duration::from_millis(5));
}

#[test]
#[ignore]
fn snapshot_time() {
    let mut s = Shell::start("perf-snapshot", 50, 200);
    s.run("seq -f 'src/module/file_%g.rs:10:4: warning: something or other happened here' 1 60000");
    let mut times = Vec::new();
    let mut lines = 0;
    for _ in 0..20 {
        let start = Instant::now();
        lines = s.snapshot().lines.len();
        times.push(start.elapsed());
    }
    times.sort();
    println!("\nsnapshot of a full history ({lines} lines) fetched over the socket: median {:.1} ms", times[10].as_secs_f64() * 1e3);
    let start = Instant::now();
    let snap = plucky::watch::fetch(&s.socket, Some(2000)).unwrap();
    println!("snapshot limited to 2,000 rows ({} lines): {:.1} ms", snap.lines.len(), start.elapsed().as_secs_f64() * 1e3);
    assert!(times[10] < Duration::from_secs(2));
}

/// Variants of the watcher side by side, interleaved so that drift in the
/// machine's load affects them all alike. `PLUCKY_VARIANTS` is a list like
/// `name:VAR=1,other:VAR=1+VAR2=1`; each is run with those variables set.
#[test]
#[ignore]
fn compare_variants() {
    let dir = scratch("perf-compare");
    let spec = std::env::var("PLUCKY_VARIANTS").unwrap_or_default();
    let mut variants: Vec<(String, Vec<(String, String)>)> = vec![("direct".into(), vec![]), ("watched".into(), vec![])];
    for v in spec.split(',').filter(|v| !v.is_empty()) {
        let (name, vars) = v.split_once(':').unwrap();
        let vars = vars.split('+').map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).unwrap()).collect();
        variants.push((name.to_string(), vars));
    }
    let rounds: usize = std::env::var("PLUCKY_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(7);
    for (name, data) in [("plain text", plain(256 << 20)), ("coloured listing", coloured(256 << 20))] {
        let file = dir.join("data");
        std::fs::write(&file, &data).unwrap();
        let f = file.to_str().unwrap();
        let mut times: Vec<Vec<f64>> = vec![Vec::new(); variants.len()];
        for _ in 0..rounds {
            for (i, (vname, vars)) in variants.iter().enumerate() {
                let env: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let cmd: Vec<&str> = if vname == "direct" { vec!["cat", f] } else { vec![PLUCKY, "watch", "--", "cat", f] };
                let mut p = Pty::spawn(&cmd, &env, 50, 200);
                let start = Instant::now();
                loop {
                    match p.read_some(1000) {
                        None => break,
                        Some(n) => {
                            p.out.clear();
                            if n == 0 && p.try_wait().is_some() {
                                break;
                            }
                        }
                    }
                }
                times[i].push(start.elapsed().as_secs_f64());
                p.finish();
            }
        }
        println!("\n{name}, 256 MB, {rounds} rounds (MB/s):");
        for (i, (vname, _)) in variants.iter().enumerate() {
            let mut t = times[i].clone();
            t.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("  {vname:<14} best {:>5.0}   median {:>5.0}   worst {:>5.0}", 256.0 / t[0], 256.0 / t[t.len() / 2], 256.0 / t[t.len() - 1]);
        }
    }
}
