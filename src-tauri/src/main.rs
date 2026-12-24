// Prevents console window on Windows in release — do not remove
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // CLI mode: `cargo run -- scan [--json]`
    // Resolve mo path before ANY mole operations.
    if args.get(1).map(|s| s.as_str()) == Some("scan") {
        devdisk_lib::mole::init_mo_path(devdisk_lib::setup::resolve_mo_path());
        run_cli_scan();
        return;
    }

    // Self-test: `devdisk selftest [report-file]` — one throwaway file to the
    // Trash plus a refused request for ~/Documents. Used to verify a signed
    // build has the Finder permission it needs.
    if args.get(1).map(|s| s.as_str()) == Some("selftest") {
        let (passed, report) = devdisk_lib::actions::trash_selftest();
        print!("{report}");
        if let Some(out) = args.get(2) {
            let _ = std::fs::write(out, &report);
        }
        std::process::exit(if passed { 0 } else { 1 });
    }

    // Privileged helper mode: `devdisk fan-set <auto|percent>` — invoked by
    // the GUI through the macOS administrator prompt (runs as root).
    if args.get(1).map(|s| s.as_str()) == Some("fan-set") {
        // This branch runs as root. It accepts exactly the three requests
        // the app itself makes and nothing else — no number parsing, no
        // extra arguments, no fall-back default.
        let percent = match (args.get(2).map(|s| s.as_str()), args.len()) {
            (Some("auto"), 3) => None,
            (Some("60"), 3) => Some(60.0),
            (Some("100"), 3) => Some(100.0),
            _ => {
                eprintln!("usage: devdisk fan-set <auto|60|100>");
                std::process::exit(2);
            }
        };
        match devdisk_lib::system::smc_fan::apply_fan_mode(percent) {
            Ok(msg) => {
                println!("{msg}");
                return;
            }
            Err(e) => {
                eprintln!("fan-set error: {e}");
                std::process::exit(1);
            }
        }
    }

    // Privileged helper mode: `devdisk admin-run <task>…` — same rules: runs as
    // root, accepts only ids from the fixed list in system::admin.
    if args.get(1).map(|s| s.as_str()) == Some("admin-run") {
        match devdisk_lib::system::admin::helper_main(&args[2..]) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("admin-run error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    // `devdisk app-remove <hex>` — root. Accepts one request, checks it against
    // a plan it makes itself, and deletes nothing (see uninstall::remove).
    if args.get(1).map(|s| s.as_str()) == Some("app-remove") && args.len() == 3 {
        match devdisk_lib::uninstall::remove::helper_main(&args[2]) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    // `devdisk startup-item <hex>` — root. One file in a system launch folder.
    if args.get(1).map(|s| s.as_str()) == Some("startup-item") && args.len() == 3 {
        match devdisk_lib::system::startup::helper_main(&args[2]) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    // Default: launch the Tauri GUI (lib::run() also calls init_mo_path)
    devdisk_lib::run();
}

fn run_cli_scan() {
    use devdisk_lib::inventory;

    eprintln!("DevDisk — scanning disk via mole...");

    match inventory::build_inventory() {
        Ok(inv) => {
            match serde_json::to_string_pretty(&inv) {
                Ok(json) => println!("{json}"),
                Err(e) => {
                    eprintln!("Serialisation error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("Scan failed: {e}");
            std::process::exit(1);
        }
    }
}
