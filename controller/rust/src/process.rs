//! Bounded Unix subprocess and pipe handling for trusted local executables.

use crate::{Error, Result};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) fn capture(
    command: &mut Command,
    input: &[u8],
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>> {
    if Instant::now() >= deadline {
        return Err(Error("child process timed out"));
    }
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let output = read_pipes(&mut child, input, limit, deadline);
    if output.is_err() {
        if let Ok(id) = i32::try_from(child.id())
            && let Some(group) = rustix::process::Pid::from_raw(id)
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    output
}

fn read_pipes(
    child: &mut std::process::Child,
    mut input: &[u8],
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::ErrorKind::{BrokenPipe, Interrupted, WouldBlock};

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().expect("piped stdout");
    if let Some(pipe) = &stdin {
        fcntl_setfl(pipe, fcntl_getfl(pipe)? | OFlags::NONBLOCK)?;
    }
    fcntl_setfl(&stdout, fcntl_getfl(&stdout)? | OFlags::NONBLOCK)?;
    let mut output = Vec::new();
    let mut block = [0; 8192];
    let mut eof = false;
    loop {
        if Instant::now() >= deadline {
            return Err(Error("child process timed out"));
        }
        if !input.is_empty()
            && let Some(pipe) = &mut stdin
        {
            match pipe.write(input) {
                Ok(written) => input = &input[written..],
                Err(error) if error.kind() == BrokenPipe => input = &[],
                Err(error) if matches!(error.kind(), Interrupted | WouldBlock) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if input.is_empty() {
            stdin.take();
        }
        if !eof {
            match stdout.read(&mut block) {
                Ok(0) => eof = true,
                Ok(count) => {
                    if output.len() + count > limit {
                        return Err(Error("child output exceeds the verification size limit"));
                    }
                    output.extend_from_slice(&block[..count]);
                    continue;
                }
                Err(error) if matches!(error.kind(), Interrupted | WouldBlock) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(Error("child process failed"));
            }
            if eof {
                return Ok(output);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_exit_does_not_extend_the_deadline_for_inherited_pipes() {
        let deadline = Duration::from_millis(100);
        let start = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "/bin/sleep 5 &"]);
        let error = capture(&mut command, b"", 32, start + deadline).unwrap_err();
        assert_eq!(error.to_string(), "child process timed out");
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
