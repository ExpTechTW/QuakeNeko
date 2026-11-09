//! QuakeNeko binary: parses the command line and starts the runtime.

use std::path::PathBuf;

use quakeneko::runtime::{RunOptions, run};

const HELP: &str = "\
QuakeNeko — real-time seismic waveform viewer and earthquake locator

USAGE:
    quakeneko [OPTIONS]

OPTIONS:
    --config <PATH>        Use this config file instead of the platform default
    --smoke-test [FRAMES]  Open the window, render FRAMES frames (default 10) without
                           connecting (no network), print a summary and exit
    -h, --help             Show this help
    -V, --version          Show the version
";

fn parse_args(args: impl IntoIterator<Item = String>) -> anyhow::Result<Option<RunOptions>> {
    let mut opts = RunOptions::default();
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("quakeneko {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--config" => {
                let p = it
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--config needs a path"))?;
                opts.config_path = Some(PathBuf::from(p));
            }
            "--smoke-test" => {
                let frames = match it.peek().and_then(|v| v.parse::<u32>().ok()) {
                    Some(n) => {
                        it.next();
                        n
                    }
                    None => 10,
                };
                opts.smoke_test = Some(frames.max(1));
            }
            other => anyhow::bail!("unknown argument {other:?} (see --help)"),
        }
    }
    Ok(Some(opts))
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let Some(opts) = parse_args(std::env::args().skip(1))? else {
        return Ok(());
    };
    run(opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_options() {
        let o = parse_args(args(&["--config", "x.toml", "--smoke-test", "5"]))
            .unwrap()
            .unwrap();
        assert_eq!(o.config_path, Some(PathBuf::from("x.toml")));
        assert_eq!(o.smoke_test, Some(5));
        assert!(
            parse_args(args(&["--demo"])).is_err(),
            "the Demo flag is gone"
        );
        let o = parse_args(args(&["--smoke-test"])).unwrap().unwrap();
        assert_eq!(o.smoke_test, Some(10));
        assert!(parse_args(args(&["--bogus"])).is_err());
        assert!(parse_args(args(&["--config"])).is_err());
        assert!(parse_args(args(&["--help"])).unwrap().is_none());
    }
}
