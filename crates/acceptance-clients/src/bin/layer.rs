// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-test-layer`: a layer surface that reports what it sees.
//!
//! Options: `--namespace <ns>` (default `hyperwm-test-layer`), `--layer
//! background|bottom|top|overlay` (default `top`), `--anchor
//! <top,bottom,left,right list>` (default `top,left,right`), `--size WxH`
//! (default `0x30`), `--exclusive-zone N` (default 30), `--margin T,R,B,L`,
//! `--keyboard none|exclusive|on-demand` (default `none`), `--output <name>`,
//! `--color <AARRGGBB>`.
//!
//! Events on standard output: `ready`, `configure <w> <h> -`, `close` and the
//! keyboard and pointer lines of `hyperwm-test-window`. Commands on standard
//! input: `size WxH`, `exclusive-zone N`, `keyboard <mode>`, `layer <name>`,
//! `quit`.

use std::time::Duration;

use hyperwm_acceptance_clients::{parse_color, parse_options, parse_size_option};
use hyperwm_acceptance_wl::{
    Flow, Layer, LayerOptions, LayerSurface, Seat, StdinLines, Wl, emit, parse_anchor,
    parse_keyboard, parse_size, run_loop, stdout_sink,
};

const USAGE: &str = "usage: hyperwm-test-layer [--namespace NS] [--layer background|bottom|top|overlay] \
[--anchor top,bottom,left,right] [--size WxH] [--exclusive-zone N] [--margin T,R,B,L] \
[--keyboard none|exclusive|on-demand] [--output NAME] [--color AARRGGBB]";

fn main() {
    std::process::exit(run());
}

fn parse(args: Vec<String>) -> Result<LayerOptions, String> {
    let mut options = LayerOptions::default();
    for (name, value) in parse_options(args, &[])? {
        let value = value.unwrap_or_default();
        match name.as_str() {
            "namespace" => options.namespace = value,
            "layer" => {
                options.layer = Layer::parse(&value).ok_or(format!("invalid layer {value:?}"))?
            }
            "anchor" => {
                options.anchor = parse_anchor(&value)
                    .ok_or(format!("invalid anchor list {value:?}"))?
                    .0
            }
            "size" => {
                let (w, h) = parse_size_option(&name, &value)?;
                options.size = (w as u32, h as u32);
            }
            "exclusive-zone" => {
                options.exclusive_zone = value
                    .parse()
                    .map_err(|_| format!("invalid exclusive zone {value:?}"))?
            }
            "margin" => {
                let parts: Vec<i32> = value
                    .split(',')
                    .map(|p| p.trim().parse::<i32>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("invalid margin {value:?}"))?;
                let [t, r, b, l] = parts[..] else {
                    return Err(format!("margin needs four values, got {value:?}"));
                };
                options.margin = (t, r, b, l);
            }
            "keyboard" => {
                options.keyboard =
                    parse_keyboard(&value).ok_or(format!("invalid keyboard mode {value:?}"))?
            }
            "output" => options.output = Some(value),
            "color" => options.color = parse_color(&value)?,
            other => return Err(format!("unknown option --{other}")),
        }
    }
    Ok(options)
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return 0;
    }
    let options = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("hyperwm-test-layer: {e}\n{USAGE}");
            return 2;
        }
    };
    match serve(options) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hyperwm-test-layer: {e}");
            1
        }
    }
}

fn serve(options: LayerOptions) -> std::io::Result<i32> {
    let wl = Wl::connect()?;
    let sink = stdout_sink();
    let _seat = Seat::new(&wl, sink.clone());
    let surface = LayerSurface::new(&wl, sink, options)?;
    surface.wait_configured(&wl, Duration::from_secs(10))?;
    wl.roundtrip(Duration::from_secs(5))?;
    emit("ready");

    let mut stdin = StdinLines::new();
    let code = run_loop(
        &wl,
        &mut stdin,
        None,
        |line| command(&surface, line),
        || {
            if surface.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    )?;
    Ok(code.unwrap_or(0))
}

fn command(surface: &LayerSurface, line: &str) -> Flow {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    match name {
        "size" => match parse_size(rest) {
            Some((w, h)) => surface.set_size(w as u32, h as u32),
            None => eprintln!("hyperwm-test-layer: size: expected WxH, got {rest:?}"),
        },
        "exclusive-zone" => match rest.parse() {
            Ok(zone) => surface.set_exclusive_zone(zone),
            Err(_) => eprintln!("hyperwm-test-layer: exclusive-zone: invalid number {rest:?}"),
        },
        "keyboard" => match parse_keyboard(rest) {
            Some(mode) => surface.set_keyboard(mode),
            None => eprintln!("hyperwm-test-layer: keyboard: invalid mode {rest:?}"),
        },
        "layer" => match Layer::parse(rest) {
            Some(layer) => surface.set_layer(layer),
            None => eprintln!("hyperwm-test-layer: layer: invalid layer {rest:?}"),
        },
        "quit" => return Flow::Quit(0),
        other => eprintln!("hyperwm-test-layer: unknown command {other:?}"),
    }
    Flow::Continue
}
