//! Text-mode Swift Launcher (same engine as the window app).

use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use swift_core::*;
use swift_core::settings;

fn usage() -> String {
    format!(
        "{name} {ver} (text mode)\n\n\
         USAGE:\n  swift-launcher-cli                 interactive\n  swift-launcher-cli --yes           install with defaults\n\n\
         OPTIONS:\n  -v, --version <MC>   Minecraft version, e.g. 1.21.4 (default: newest supported)\n  \
         -r, --ram <2-8>      RAM in GB (default: chosen from your system)\n  \
         -l, --list           list supported Minecraft versions\n  \
         -y, --yes            do not ask questions\n      --uninstall      remove the Swift profile and its mods\n  \
         -h, --help           show this help",
        name = APP_NAME,
        ver = APP_VERSION
    )
}

struct Args {
    version: Option<String>,
    ram: Option<u32>,
    list: bool,
    yes: bool,
    uninstall: bool,
    mc_dir: Option<PathBuf>,
}

fn parse_args() -> Res<Option<Args>> {
    let mut a = Args { version: None, ram: None, list: false, yes: false, uninstall: false, mc_dir: None };
    let mut it = env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{} needs a value", name));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(None);
            }
            "-l" | "--list" => a.list = true,
            "-y" | "--yes" => a.yes = true,
            "--uninstall" => a.uninstall = true,
            "-v" | "--version" => a.version = Some(value("--version")?),
            "-r" | "--ram" => {
                let r: u32 = value("--ram")?.parse().map_err(|_| "--ram must be a number from 2 to 8".to_string())?;
                if !(2..=8).contains(&r) {
                    return Err("--ram must be a number from 2 to 8".into());
                }
                a.ram = Some(r);
            }
            "--mc-dir" => a.mc_dir = Some(PathBuf::from(value("--mc-dir")?)),
            other => return Err(format!("Unknown option {}\n\n{}", other, usage())),
        }
    }
    Ok(Some(a))
}

fn prompt(text: &str) -> String {
    print!("{}", text);
    let _ = io::stdout().flush();
    let mut s = String::new();
    let _ = io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

fn run() -> Res<bool> {
    let args = match parse_args()? {
        Some(a) => a,
        None => return Ok(false),
    };
    let cfg = Config::from_env();
    let net = Net::new();
    let log = |m: &str| println!("{}", m);
    let mc_dir = args.mc_dir.clone().unwrap_or_else(minecraft_dir);

    if args.list {
        for v in supported_versions(&net, &cfg)? {
            println!("{}", v);
        }
        return Ok(false);
    }
    if args.uninstall {
        uninstall(&mc_dir, &log)?;
        return Ok(false);
    }

    let interactive = !args.yes && args.version.is_none() && args.ram.is_none();
    let mut opt = Options::new(mc_dir.clone());
    opt.version = args.version.clone();
    opt.ram = args.ram;
    let saved = settings::load();
    opt.mods = mods_for(saved.culling_extras);
    opt.video_options = saved.first_launch_video;

    if interactive {
        println!("{} {}\nMinecraft folder: {}\n", APP_NAME, APP_VERSION, mc_dir.display());
        println!("Loading supported versions...");
        let versions = supported_versions(&net, &cfg)?;
        if versions.is_empty() {
            return Err("Could not find a supported Minecraft version.".into());
        }
        let shown: Vec<&str> = versions.iter().take(8).map(|s| s.as_str()).collect();
        println!("Newest supported: {}", shown.join(", "));
        let pick = prompt(&format!("Minecraft version [{}]: ", versions[0]));
        if !pick.is_empty() {
            opt.version = Some(pick);
        }
        let rec = performance::default_ram_gb();
        let r = prompt(&format!("RAM in GB, 2-8 [{}]: ", rec));
        if !r.is_empty() {
            match r.parse::<u32>() {
                Ok(n) if (2..=8).contains(&n) => opt.ram = Some(n),
                _ => return Err("RAM must be a number from 2 to 8.".into()),
            }
        }
        println!();
    }
    install(&net, &cfg, &opt, &log, &|_| {})?;
    Ok(interactive)
}

fn main() {
    let interactive_hint = env::args().len() == 1;
    let pause = |on: bool| {
        if on {
            prompt("\nPress Enter to close...");
        }
    };
    match run() {
        Ok(interactive) => pause(interactive),
        Err(e) => {
            eprintln!("Error: {}", e);
            pause(interactive_hint);
            std::process::exit(1);
        }
    }
}
