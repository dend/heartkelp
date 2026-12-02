use heartkelp::app::App;
use heartkelp::platform::Wl;

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("heartkelp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let (mut wl, mut event_loop) = match Wl::connect() {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("heartkelp: cannot connect to a Wayland compositor: {e}");
            eprintln!("heartkelp: a Wayland session is required (X11 is not supported)");
            std::process::exit(1);
        }
    };
    let mut app = App::new(&mut wl);
    while !app.should_quit() {
        if let Err(e) = event_loop.dispatch(app.timeout(&wl), &mut wl) {
            eprintln!("heartkelp: lost the Wayland connection: {e}");
            break;
        }
        app.handle_events(&mut wl);
        wl.pump(&mut app);
        // Anything the passes asked for (opening a window, starting a
        // recording) happens before the loop sleeps again.
        app.apply_actions(&mut wl);
    }
    app.shutdown();
}
