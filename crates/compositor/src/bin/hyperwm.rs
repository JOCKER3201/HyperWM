// HyperWM: the entry point of the standalone window
// manager `hyperwm`. Everything its startup does lives in the library
// module `main`, so that the `hyper-shell`
// binary can run the same startup with a shell registered.
//
// `hyperwm kiosk ...` is not the window manager: it is the client of the
// kiosk outputs' IPC request (docs/KIOSK.md section 4), which talks to the
// running instance and starts a program on a kiosk output's socket.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("kiosk") {
        std::process::exit(hyperwm_compositor::kiosk::ipc::kiosk_command(&args[2..]));
    }

    std::process::exit(hyperwm_compositor::main::main(args, None));
}
