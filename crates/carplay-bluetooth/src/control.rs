//! Where control lines come from (libs/bluetooth "Control lines"): a FIFO
//! named by `--control`, else stdin. Each line arrives on a channel;
//! parsing is [`crate::cars::Command`].

use std::io::BufRead;
use std::path::Path;

use tokio::io::AsyncBufReadExt;
use tokio::net::unix::pipe;
use tokio::sync::mpsc;

/// Reads lines from the FIFO at `path`. It is opened for reading and
/// writing, so writers can come and go without an end of file.
pub fn read_fifo(path: &Path) -> std::io::Result<mpsc::UnboundedReceiver<String>> {
    let receiver = pipe::OpenOptions::new()
        .read_write(true)
        .open_receiver(path)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let path = path.display().to_string();
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(receiver).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    if tx.send(line).is_err() {
                        return;
                    }
                }
                Ok(None) => return,
                Err(err) => {
                    tracing::warn!(%err, path, "reading the control FIFO failed");
                    return;
                }
            }
        }
    });
    Ok(rx)
}

/// Reads lines from stdin until its end of file, which changes nothing.
pub fn read_stdin() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    // A plain thread, not tokio's blocking pool: a read blocked on a
    // terminal would otherwise keep the runtime from shutting down.
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[tokio::test]
    async fn the_fifo_outlives_its_writers() {
        let dir = crate::order::tests::temp_dir("control");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("control");
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let mut rx = read_fifo(&path).unwrap();
        for line in ["new on", "accept 00:11:22:33:44:55"] {
            let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            writeln!(writer, "{line}").unwrap();
            drop(writer);
            let got = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap();
            assert_eq!(got.as_deref(), Some(line));
        }
        // No writer left, and still no end of file.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), rx.recv())
                .await
                .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn only_a_fifo_will_do() {
        let dir = crate::order::tests::temp_dir("control-file");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("control");
        std::fs::write(&path, "new on\n").unwrap();
        assert!(read_fifo(&path).is_err());
        assert!(read_fifo(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
