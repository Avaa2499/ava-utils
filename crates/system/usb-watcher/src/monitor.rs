use super::*;
use std::io::{BufRead, BufReader};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

pub(super) struct Monitor {
    child: Child,
    reader: BufReader<UnixStream>,
}

impl Monitor {
    pub(super) fn start(executable: &Path) -> io::Result<Self> {
        let (reader, writer) = UnixStream::pair()?;
        // Wake only to check cancellation. Device data comes from udev events.
        reader.set_read_timeout(Some(Duration::from_millis(100)))?;
        let child = Command::new(executable)
            .args([
                "monitor",
                "--udev",
                "--property",
                "--subsystem-match=usb/usb_device",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .spawn()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("cannot start {}: {error}", executable.display()),
                )
            })?;
        Ok(Self {
            child,
            reader: BufReader::new(reader),
        })
    }

    pub(super) fn next(
        &mut self,
        ctx: &dyn Ctx<Response>,
    ) -> Result<Option<BTreeMap<String, String>>, Error> {
        let mut properties = BTreeMap::new();
        let mut line = Vec::new();
        while !ctx.stopping() {
            match self.reader.read_until(b'\n', &mut line) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "udevadm closed its event stream",
                    )
                    .into());
                }
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    let text = text.trim_end_matches(['\r', '\n']);
                    if text.is_empty() && !properties.is_empty() {
                        return Ok(Some(properties));
                    }
                    if text.starts_with("UDEV ") {
                        properties.clear();
                    } else if let Some((key, value)) = text.split_once('=') {
                        properties.insert(key.to_owned(), value.to_owned());
                    }
                    line.clear();
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(None)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
