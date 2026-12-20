use plucky::watch;
use std::path::PathBuf;

const USAGE: &str = "\
usage: plucky watch [--login] [--socket PATH] [--history ROWS] [-- COMMAND...]
       plucky dump [--json] [--rows N]
       plucky init bash          print the shell integration
       plucky pick [--depth N]   choose from the watched output (bound to a key by init)
       plucky matches [--depth N]  list what pick would offer
       plucky config             print the built-in configuration
";

fn socket() -> PathBuf {
    match std::env::var_os("PLUCKY_SOCK") {
        Some(s) => PathBuf::from(s),
        None => {
            eprintln!("plucky: this shell is not being watched (PLUCKY_SOCK is not set)");
            std::process::exit(1);
        }
    }
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("plucky: {msg}");
    std::process::exit(1);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let sub = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    match sub.as_str() {
        "watch" => {
            let mut opts =
                watch::Options { cmd: Vec::new(), login: false, socket: None, history: 50_000 };
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--login" => opts.login = true,
                    "--socket" => {
                        i += 1;
                        opts.socket = rest.get(i).map(PathBuf::from);
                    }
                    "--history" => {
                        i += 1;
                        opts.history = rest
                            .get(i)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or_else(|| fail("--history needs a number"));
                    }
                    "--" => {
                        opts.cmd = rest[i + 1..].to_vec();
                        break;
                    }
                    other => fail(format!("unknown option {other}\n{USAGE}")),
                }
                i += 1;
            }
            watch::run(opts);
        }
        "dump" => {
            let json = rest.iter().any(|a| a == "--json");
            let rows = rest
                .iter()
                .position(|a| a == "--rows")
                .and_then(|i| rest.get(i + 1))
                .and_then(|s| s.parse().ok());
            let snap = watch::fetch(&socket(), rows).unwrap_or_else(|e| fail(e));
            if json {
                println!("{}", serde_json::to_string(&snap).unwrap());
                return;
            }
            for (i, line) in snap.lines.iter().enumerate() {
                for c in &snap.commands {
                    if c.output == i {
                        println!(
                            "--- command: {:?} cwd: {} exit: {}",
                            c.text,
                            c.cwd.as_deref().unwrap_or("?"),
                            c.exit.map_or("running".into(), |e| e.to_string()),
                        );
                    }
                    if c.end == i && !c.running {
                        println!("--- end");
                    }
                }
                println!("{line}");
            }
        }
        "pick" | "matches" => {
            let depth = rest
                .iter()
                .position(|a| a == "--depth")
                .and_then(|i| rest.get(i + 1))
                .and_then(|s| s.parse().ok());
            let config = plucky::config::Config::from_files().unwrap_or_else(|e| fail(e));
            let rows = (config.rows > 0).then_some(config.rows);
            let snap = watch::fetch(&socket(), rows).unwrap_or_else(|e| fail(e));
            if sub == "matches" {
                // What the picker would offer, for trying matchers out.
                let all = plucky::matcher::find_all(&snap, &config.matchers);
                for m in plucky::matcher::resolve(&all, depth.unwrap_or(config.depth)) {
                    println!("{}\t{}\t{}", m.depth, config.matchers[m.matcher].name, m.text);
                }
                return;
            }
            match plucky::pick::run(snap, config, depth) {
                Ok(Some(text)) => print!("{text}"),
                Ok(None) => std::process::exit(1),
                Err(e) => fail(format!("cannot use the terminal: {e}")),
            }
        }
        "config" => print!("{}", plucky::config::DEFAULT),
        "init" => match rest.first().map(String::as_str) {
            Some("bash") => print!("{}", plucky::init::bash()),
            _ => fail("only bash is supported: plucky init bash"),
        },
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
}
