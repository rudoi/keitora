//! Running the tools a bundle needs (cargo, rustc, and on macOS xcrun, codesign, hdiutil):
//! a failure is the bundle's, naming the program.

use std::process::Command;

/// Run `cmd` with its output on the console (the release build's progress).
pub fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("could not run {:?}: {e}", cmd.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} failed ({status})", cmd.get_program()))
    }
}

/// Run `cmd` and return what it printed (stdout, then stderr).
pub fn output(cmd: &mut Command) -> Result<String, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("could not run {:?}: {e}", cmd.get_program()))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("{:?} failed: {text}", cmd.get_program()))
    }
}

/// Run `cmd` and return its stdout alone, for output a parser reads (cargo writes lock waits and
/// warnings to stderr); a failure names both streams.
pub fn stdout(cmd: &mut Command) -> Result<String, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("could not run {:?}: {e}", cmd.get_program()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{:?} failed: {}{}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command printing `out` on stdout and `err` on stderr.
    fn both_streams() -> Command {
        if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo out& echo err 1>&2"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "echo out; echo err 1>&2"]);
            c
        }
    }

    #[test]
    fn stdout_is_only_what_the_tool_printed_there() {
        // cargo's lock waits and warnings go to stderr: they must never reach a JSON parser.
        assert_eq!(stdout(&mut both_streams()).unwrap().trim(), "out");
        assert!(output(&mut both_streams()).unwrap().contains("err"));
    }
}
