use super::{Content, Error, Response, check_stopping, setting};
use au_core::Ctx;
use std::env;
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};

const TEXT: &str = "text/plain;charset=utf-8";

pub(super) enum Desktop {
    Wayland { copy: String, paste: String },
    X11 { xclip: String },
}

impl Desktop {
    pub(super) fn from_settings(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let backend = setting(ctx, "backend", "auto");
        let copy = executable(ctx, "wl_copy", "wl-copy")?;
        let paste = executable(ctx, "wl_paste", "wl-paste")?;
        let xclip = executable(ctx, "xclip", "xclip")?;
        let wayland = match backend.as_str() {
            "auto" => ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
                .iter()
                .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty())),
            "wayland" => true,
            "x11" => false,
            _ => {
                return Err(Error::InvalidSetting {
                    name: "backend",
                    value: backend,
                });
            }
        };
        Ok(if wayland {
            Self::Wayland { copy, paste }
        } else {
            Self::X11 { xclip }
        })
    }

    pub(super) fn read(&self, ctx: &mut dyn Ctx<Response>) -> Result<Content, Error> {
        let mut list = match self {
            Self::Wayland { paste, .. } => {
                let mut command = Command::new(paste);
                command.arg("--list-types");
                command
            }
            Self::X11 { xclip } => {
                let mut command = x11(xclip);
                command.args(["-out", "-target", "TARGETS"]);
                command
            }
        };
        let types = capture(&mut list, ctx)?;
        let types = String::from_utf8(types).map_err(Error::InvalidText)?;
        let types: Vec<_> = types.lines().collect();
        let target = [TEXT, "UTF8_STRING", "text/plain", "STRING"]
            .into_iter()
            .find_map(|preferred| {
                types
                    .iter()
                    .copied()
                    .find(|offered| offered.eq_ignore_ascii_case(preferred))
            })
            .or_else(|| types.into_iter().find(|offered| image_type(offered)))
            .ok_or(Error::UnsupportedContent)?;

        let mut command = match self {
            Self::Wayland { paste, .. } => {
                let mut command = Command::new(paste);
                command.args(["--no-newline", "--type", target]);
                command
            }
            Self::X11 { xclip } => {
                let mut command = x11(xclip);
                command.args(["-out", "-target", target]);
                command
            }
        };
        let bytes = capture(&mut command, ctx)?;
        if image_type(target) {
            Ok(Content::Image {
                media_type: target.into(),
                bytes,
            })
        } else if target == "STRING" {
            Ok(Content::Text(bytes.into_iter().map(char::from).collect()))
        } else {
            String::from_utf8(bytes)
                .map(Content::Text)
                .map_err(Error::InvalidText)
        }
    }

    pub(super) fn write_command<'a>(
        &self,
        content: &'a Content,
    ) -> Result<(Command, &'a [u8]), Error> {
        let (target, bytes) = match content {
            Content::Text(text) => (TEXT, text.as_bytes()),
            Content::Image { media_type, bytes } if image_type(media_type) && !bytes.is_empty() => {
                (media_type.as_str(), bytes.as_slice())
            }
            Content::Image { .. } => return Err(Error::InvalidImage),
        };
        let mut command = match self {
            Self::Wayland { copy, .. } => {
                let mut command = Command::new(copy);
                command.args(["--type", target]);
                command
            }
            Self::X11 { xclip } => {
                let mut command = x11(xclip);
                let target = if target == TEXT {
                    "UTF8_STRING"
                } else {
                    target
                };
                command.args(["-in", "-silent", "-target", target]);
                command
            }
        };
        command.stdin(Stdio::piped());
        command.stdout(Stdio::null());
        command.stderr(Stdio::null());
        Ok((command, bytes))
    }
}

fn executable(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<String, Error> {
    let value = setting(ctx, name, default);
    if value.is_empty() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value)
}

fn image_type(value: &str) -> bool {
    value.split_once('/').is_some_and(|(category, subtype)| {
        category.eq_ignore_ascii_case("image")
            && !subtype.is_empty()
            && subtype
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'+-.^_`|~".contains(&byte))
    })
}

fn x11(executable: &str) -> Command {
    let mut command = Command::new(executable);
    command.args(["-selection", "clipboard"]);
    command
}

fn capture(command: &mut Command, ctx: &mut dyn Ctx<Response>) -> Result<Vec<u8>, Error> {
    check_stopping(ctx)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing clipboard output pipe"))?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            check_stopping(ctx)?;
            let size = stdout.read(&mut buffer)?;
            if size == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..size]);
            ctx.progress();
        }
        Ok(bytes)
    })();
    finish(child, command, result, ctx)
}

pub(super) fn write(
    mut child: Child,
    command: &Command,
    bytes: &[u8],
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let result = (|| {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing clipboard input pipe"))?;
        for chunk in bytes.chunks(64 * 1024) {
            check_stopping(ctx)?;
            stdin.write_all(chunk)?;
            ctx.progress();
        }
        Ok(())
    })();
    finish(child, command, result, ctx)
}

fn finish<T>(
    mut child: Child,
    command: &Command,
    result: Result<T, Error>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<T, Error> {
    if matches!(&result, Err(Error::Stopped)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ctx.progress();
    if !status.success() && !matches!(&result, Err(Error::Stopped)) {
        return Err(Error::ToolFailed {
            tool: command.get_program().to_string_lossy().into(),
            status,
        });
    }
    result
}
