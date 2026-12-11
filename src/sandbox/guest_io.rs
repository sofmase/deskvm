//! Guest framing with an explicit boundary before command dispatch.
use super::*;

#[derive(Debug)]
pub(super) struct Failure {
    message: String,
    pub retry_connect: bool,
    pub canceled_before_dispatch: bool,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            retry_connect: false,
            canceled_before_dispatch: false,
        }
    }
}

pub(super) struct Admission {
    pub deadline: Instant,
    pub cancel: Option<std::sync::Arc<AtomicBool>>,
}
impl Admission {
    pub fn check(&self) -> Result<(), Failure> {
        if INTERRUPTED.load(Ordering::Acquire)
            || self
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(Failure {
                message: "Command canceled before dispatch.".into(),
                retry_connect: false,
                canceled_before_dispatch: true,
            });
        }
        if Instant::now() >= self.deadline {
            return Err("deadline exceeded before dispatch".into());
        }
        Ok(())
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

pub(super) fn exchange(
    file: &mut (impl Read + Write),
    request: &[u8],
    stdout: &mut impl Write,
    stderr: &mut impl Write,
    sent: &AtomicBool,
    admission: &Admission,
) -> Result<(i32, bool), Failure> {
    let mut ready = false;
    let mut bytes = 0usize;
    loop {
        let mut head = [0u8; 5];
        file.read_exact(&mut head).map_err(|error| Failure {
            message: format!(
                "guest stream {} dispatch: {error}",
                if ready { "after" } else { "before" }
            ),
            retry_connect: !ready
                && matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ),
            canceled_before_dispatch: false,
        })?;
        let len = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
        if len > 32768 || bytes + len > MAX_OUTPUT {
            return Err("guest output limit exceeded".into());
        }
        bytes += len;
        let mut data = vec![0; len];
        file.read_exact(&mut data).map_err(|e| e.to_string())?;
        match head[0] {
            b'H' if !ready && data == b"deskvm-run/1" => {
                // This is the last safe admission boundary. Any failure after
                // starting this write is nonretryable, even if `sent` is false.
                admission.check()?;
                file.write_all(&(request.len() as u32).to_be_bytes())
                    .and_then(|_| file.write_all(request))
                    .map_err(|e| e.to_string())?;
                ready = true;
                sent.store(true, Ordering::Release);
            }
            b'O' if ready => stdout
                .write_all(&data)
                .and_then(|_| stdout.flush())
                .map_err(|e| e.to_string())?,
            b'E' if ready => stderr
                .write_all(&data)
                .and_then(|_| stderr.flush())
                .map_err(|e| e.to_string())?,
            b'X' | b'C' if ready && len == 1 => return Ok((data[0] as i32, head[0] == b'C')),
            b'F' if ready => return Err(String::from_utf8_lossy(&data).into_owned().into()),
            _ => return Err("unexpected guest response".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::os::unix::net::UnixStream;

    fn open_admission() -> Admission {
        Admission {
            deadline: Instant::now() + Duration::from_secs(5),
            cancel: None,
        }
    }
    struct Stream {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
        fail_after: usize,
    }
    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }
    impl Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let count = buf.len().min(self.fail_after - self.output.len());
            if count == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.output.extend_from_slice(&buf[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn only_a_closed_pre_hello_stream_allows_connection_retry() {
        let mut stream = Stream {
            input: Cursor::new(Vec::new()),
            output: Vec::new(),
            fail_after: usize::MAX,
        };
        let sent = AtomicBool::new(false);
        let error = exchange(
            &mut stream,
            b"touch\0once",
            &mut Vec::new(),
            &mut Vec::new(),
            &sent,
            &open_admission(),
        )
        .unwrap_err();
        assert!(error.retry_connect);
        assert!(stream.output.is_empty());
        assert!(!sent.load(Ordering::Acquire));
        stream.input = Cursor::new(b"H\x00\x00\x00\x03bad".to_vec());
        assert!(
            !exchange(
                &mut stream,
                b"touch\0once",
                &mut Vec::new(),
                &mut Vec::new(),
                &sent,
                &open_admission()
            )
            .unwrap_err()
            .retry_connect
        );
        assert!(stream.output.is_empty());
    }

    #[test]
    fn partial_request_write_is_not_retryable_even_when_cancel_flag_is_unsent() {
        let mut stream = Stream {
            input: Cursor::new(b"H\x00\x00\x00\x0cdeskvm-run/1".to_vec()),
            output: Vec::new(),
            fail_after: 2,
        };
        let sent = AtomicBool::new(false);
        let error = exchange(
            &mut stream,
            b"touch\0once",
            &mut Vec::new(),
            &mut Vec::new(),
            &sent,
            &open_admission(),
        )
        .unwrap_err();
        assert_eq!(stream.output.len(), 2);
        assert!(!sent.load(Ordering::Acquire));
        assert!(!error.retry_connect);
    }

    #[test]
    fn disconnect_after_receiving_a_command_never_authorizes_replay() {
        let (mut host, mut guest) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            guest.write_all(b"H\x00\x00\x00\x0cdeskvm-run/1").unwrap();
            let mut length = [0; 4];
            guest.read_exact(&mut length).unwrap();
            let mut request = vec![0; u32::from_be_bytes(length) as usize];
            guest.read_exact(&mut request).unwrap();
            assert_eq!(request, b"touch\0once");
            // The command may have executed; its outcome is lost with the peer.
        });
        let sent = AtomicBool::new(false);
        let error = exchange(
            &mut host,
            b"touch\0once",
            &mut Vec::new(),
            &mut Vec::new(),
            &sent,
            &open_admission(),
        )
        .unwrap_err();
        worker.join().unwrap();
        assert!(sent.load(Ordering::Acquire));
        assert!(!error.retry_connect);
        assert!(error.to_string().contains("after dispatch"));
    }

    #[test]
    fn cancellation_and_expiry_while_waiting_for_hello_send_zero_request_bytes() {
        struct WaitingStream {
            socket: UnixStream,
            entered: Option<mpsc::Sender<()>>,
        }
        impl Read for WaitingStream {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if let Some(entered) = self.entered.take() {
                    entered.send(()).unwrap();
                }
                self.socket.read(buf)
            }
        }
        impl Write for WaitingStream {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.socket.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.socket.flush()
            }
        }
        for cancel in [false, true] {
            let (host, mut guest) = UnixStream::pair().unwrap();
            guest
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let flag = std::sync::Arc::new(AtomicBool::new(false));
            let admission = Admission {
                deadline: Instant::now()
                    + if cancel {
                        Duration::from_secs(5)
                    } else {
                        Duration::from_millis(30)
                    },
                cancel: Some(flag.clone()),
            };
            let (entered, waiting) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let mut stream = WaitingStream {
                    socket: host,
                    entered: Some(entered),
                };
                let sent = AtomicBool::new(false);
                let error = exchange(
                    &mut stream,
                    b"touch\0never",
                    &mut Vec::new(),
                    &mut Vec::new(),
                    &sent,
                    &admission,
                )
                .unwrap_err();
                assert!(!sent.load(Ordering::Acquire));
                assert!(!error.retry_connect);
                assert_eq!(error.canceled_before_dispatch, cancel);
            });
            waiting.recv_timeout(Duration::from_secs(2)).unwrap();
            if cancel {
                flag.store(true, Ordering::Release);
            } else {
                std::thread::sleep(Duration::from_millis(50));
            }
            guest.write_all(b"H\x00\x00\x00\x0cdeskvm-run/1").unwrap();
            worker.join().unwrap();
            assert_eq!(guest.read(&mut [0; 16]).unwrap(), 0);
        }
    }
}
