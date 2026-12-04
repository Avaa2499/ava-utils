use std::io::{self, IsTerminal};

use au_core::{CrateAdapter, RealCtx};
use encrypter::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct Encrypter;

impl CrateAdapter for Encrypter {
    fn name(&self) -> &'static str {
        "encrypter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/encrypter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        serde_json::to_value(request(args, read_passphrase)?).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response = encrypter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

fn request(
    args: &[String],
    read_passphrase: impl FnOnce(bool) -> io::Result<String>,
) -> Result<Request, String> {
    let [command, rest @ ..] = args else {
        return Err("no command given".into());
    };
    let encrypt = match command.as_str() {
        "encrypt" => true,
        "decrypt" => false,
        _ => return Err(format!("unknown command {command:?}")),
    };
    let [file] = rest else {
        return Err(format!("wrong number of arguments for {command}"));
    };
    let file = path(file)?;
    let passphrase = read_passphrase(encrypt)
        .map_err(|error| format!("cannot read passphrase: {error}"))?
        .into();

    if encrypt {
        Ok(Request::Encrypt { file, passphrase })
    } else {
        Ok(Request::Decrypt { file, passphrase })
    }
}

fn read_passphrase(encrypt: bool) -> io::Result<String> {
    if encrypt {
        eprintln!("Keep the passphrase. Losing it permanently locks the encrypted copy.");
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return rpassword::prompt_password("Passphrase: ");
    }

    let mut passphrase = String::new();
    if stdin.read_line(&mut passphrase)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "no passphrase",
        ));
    }
    if passphrase.ends_with('\n') {
        passphrase.pop();
        if passphrase.ends_with('\r') {
            passphrase.pop();
        }
    }
    Ok(passphrase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn parses_both_commands_and_resolves_paths() {
        let encrypt = request(&args(&["encrypt", "file"]), |encrypt| {
            assert!(encrypt);
            Ok("test phrase".into())
        })
        .unwrap();
        let decrypt = request(&args(&["decrypt", "/file.age"]), |encrypt| {
            assert!(!encrypt);
            Ok("test phrase".into())
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(encrypt).unwrap(),
            serde_json::json!({"Encrypt": {
                "file": std::env::current_dir().unwrap().join("file"),
                "passphrase": "test phrase"
            }})
        );
        assert_eq!(
            serde_json::to_value(decrypt).unwrap(),
            serde_json::json!({"Decrypt": {"file": "/file.age", "passphrase": "test phrase"}})
        );
    }

    #[test]
    fn rejects_bad_arguments_without_reading_a_passphrase() {
        for words in [
            &[][..],
            &["unknown", "file"],
            &["encrypt"],
            &["decrypt", "file", "extra"],
        ] {
            assert!(request(&args(words), |_| panic!("unexpected passphrase read")).is_err());
        }
    }

    #[test]
    fn reports_passphrase_input_failure() {
        let error = request(&args(&["decrypt", "file"]), |_| {
            Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no input"))
        })
        .unwrap_err();
        assert_eq!(error, "cannot read passphrase: no input");
    }
}
