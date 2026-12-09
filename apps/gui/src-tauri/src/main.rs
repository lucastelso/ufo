use std::process::ExitCode;

fn main() -> ExitCode {
    // Must run before any thread exists.
    let workaround = ufo_gui::system::apply_webkit_workaround();
    if ufo_gui::system::running_as_root() {
        eprintln!(
            "ufo-gui: refusing to run as root; start it as your user and the daemon will ask \
             polkit when a change needs authorization"
        );
        return ExitCode::FAILURE;
    }
    ufo_gui::run(workaround)
}
