#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::{
    AppContext as _, Context, Entity, Pixels, Size, TestAppContext, Window, WindowHandle,
    base::Root,
};
use polyglot_gui::PolyglotStudio;
use std::path::PathBuf;

/// Opens a synchronous headless GPUI test window hosting an isolated
/// [`PolyglotStudio`] wrapped in `gpui_kit::base::Root`.
pub fn open_studio_window(
    cx: &mut TestAppContext,
    size: Size<Pixels>,
    initial_paths: Vec<PathBuf>,
) -> (WindowHandle<Root>, Entity<PolyglotStudio>) {
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::set_window_registry_isolated(true, cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio = None;
    let window = cx.open_window(size, |window: &mut Window, cx: &mut Context<Root>| {
        let view = cx.new(|cx| PolyglotStudio::new_isolated(initial_paths, window, cx));
        studio = Some(view.clone());
        Root::new(view, window, cx)
    });
    (window, studio.expect("window builder must create studio"))
}

#[cfg(feature = "driver")]
pub mod driver {
    use serde_json::Value;
    use std::{
        io::{BufRead as _, BufReader, Write as _},
        path::Path,
        process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    };

    /// Manages a child `polyglot-gui` process driven via `GPUI_KIT_DRIVER=stdin`.
    pub struct DriverSession {
        child: Child,
        stdin: Option<ChildStdin>,
        stdout: BufReader<ChildStdout>,
    }

    impl DriverSession {
        pub fn launch_isolated(bin: &Path, size: &str, extra_args: &[&str]) -> Self {
            let mut cmd = Command::new(bin);
            cmd.arg("--isolated")
                .args(extra_args)
                .env("GPUI_KIT_DRIVER", "stdin")
                .env("GPUI_KIT_DRIVER_SIZE", size)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit());

            let mut child = cmd
                .spawn()
                .unwrap_or_else(|err| panic!("failed to spawn {}: {err}", bin.display()));
            let stdin = child.stdin.take().expect("driver stdin must be piped");
            let stdout = BufReader::new(child.stdout.take().expect("driver stdout must be piped"));
            Self {
                child,
                stdin: Some(stdin),
                stdout,
            }
        }

        /// Sends a single driver command and returns its parsed JSON reply.
        pub fn send(&mut self, command: &str) -> Value {
            let stdin = self.stdin.as_mut().expect("driver session already closed");
            writeln!(stdin, "{command}").expect("write driver command");
            stdin.flush().expect("flush driver command");

            loop {
                let mut line = String::new();
                let n = self
                    .stdout
                    .read_line(&mut line)
                    .expect("read driver reply line");
                assert!(
                    n > 0,
                    "polyglot-gui exited before replying to driver command `{command}`"
                );
                let trimmed = line.trim();
                if trimmed.starts_with('{') {
                    return serde_json::from_str(trimmed).unwrap_or_else(|err| {
                        panic!("invalid JSON reply for `{command}`: {trimmed} ({err})")
                    });
                }
            }
        }

        /// Sends `quit` and waits for the child process to exit cleanly.
        pub fn quit(mut self) {
            let reply = self.send("quit");
            assert_eq!(
                reply.get("ok").and_then(Value::as_bool),
                Some(true),
                "quit command failed: {reply}"
            );
            drop(self.stdin.take());
            let status = self.child.wait().expect("wait for polyglot-gui exit");
            assert!(
                status.success(),
                "polyglot-gui exited with non-zero status: {status}"
            );
        }
    }

    impl Drop for DriverSession {
        fn drop(&mut self) {
            let _ = self.stdin.take();
            if let Ok(None) = self.child.try_wait() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }
}
