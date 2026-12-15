use std::io::{self, ErrorKind};
use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

const MAX_BYTES: u64 = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CommandError {
    NotFound,
    Timeout,
    Failed,
}

pub(super) async fn output(command: Command) -> Result<Output, CommandError> {
    output_with_input(command, &[]).await
}

pub(super) async fn output_with_input(
    command: Command,
    input: &[u8],
) -> Result<Output, CommandError> {
    run(command, input, DEADLINE).await
}

async fn run(
    mut command: Command,
    input: &[u8],
    deadline: Duration,
) -> Result<Output, CommandError> {
    let mut child = command
        .stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => CommandError::NotFound,
            _ => CommandError::Failed,
        })?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let exchange = async {
        let send = async move {
            if let Some(mut stdin) = stdin {
                stdin.write_all(input).await?;
            }
            Ok::<_, io::Error>(())
        };
        let ((), stdout, stderr, status) = tokio::try_join!(
            send,
            read_bounded(stdout),
            read_bounded(stderr),
            child.wait()
        )?;
        Ok::<_, io::Error>(Output {
            stdout,
            stderr,
            status,
        })
    };
    timeout(deadline, exchange)
        .await
        .map_err(|_| CommandError::Timeout)?
        .map_err(|_| CommandError::Failed)
}

async fn read_bounded(stream: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(MAX_BYTES + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("command output exceeds limit"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sends_input_then_eof_and_collects_both_outputs_and_exit_status() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat; echo diagnostic >&2; exit 2"]);
        let result = output_with_input(command, b"usage\n").await.unwrap();
        assert_eq!(result.stdout, b"usage\n");
        assert_eq!(result.stderr, b"diagnostic\n");
        assert_eq!(result.status.code(), Some(2));
    }

    #[tokio::test]
    async fn bounds_output_and_runtime_and_reports_missing_program() {
        let mut large = Command::new("head");
        large.args(["-c", "1048577", "/dev/zero"]);
        assert_eq!(output(large).await.unwrap_err(), CommandError::Failed);
        let mut slow = Command::new("sleep");
        slow.arg("5");
        assert_eq!(
            run(slow, b"", Duration::from_millis(10)).await.unwrap_err(),
            CommandError::Timeout
        );
        assert_eq!(
            output(Command::new("/missing/quota-cli"))
                .await
                .unwrap_err(),
            CommandError::NotFound
        );
    }
}
