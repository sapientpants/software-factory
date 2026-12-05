//! The credential helper built into `sf` (9.4, 13.5), which `factory-cli`
//! reaches as the hidden subcommand `sf __credential` through
//! `factory-daemon` (19.1).
//!
//! The installation token reaches `git push` through this helper alone. The
//! host writes the helper's answer, the user name and the token, into a
//! pipe, and hands the reading end to git at its number
//! ([`factory_proc::Command::pass_fd`]). git hands it on to the helper that
//! its configuration names, `sf __credential <fd>`, which copies the answer
//! from the pipe to its stdout when git asks for a credential. The token so
//! stands in no argument, no variable of an environment and no file of any
//! process (INV-1): the arguments of the helper hold the number of a
//! descriptor, and git's configuration the path of `sf`.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::ExitCode;

use crate::Error;

/// The name of the hidden subcommand.
pub const SUBCOMMAND: &str = "__credential";

/// A credential for git over HTTPS: a user name and a password, such as
/// `x-access-token` and an installation token (13.5). Its `Debug` holds the
/// user name alone.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    username: String,
    password: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credential")
            .field("username", &self.username)
            .field("password", &"<secret>")
            .finish()
    }
}

impl Credential {
    /// The credential of `username` and `password`.
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where either is empty or holds a line break or
    /// a NUL byte, which would end the attribute in git's protocol and start
    /// another.
    pub fn new(username: &str, password: &str) -> Result<Self, Error> {
        let fits = |text: &str| {
            !text.is_empty() && !text.bytes().any(|byte| matches!(byte, b'\n' | b'\r' | 0))
        };
        if fits(username) && fits(password) {
            Ok(Self {
                username: username.to_owned(),
                password: password.to_owned(),
            })
        } else {
            Err(Error::Credential)
        }
    }

    /// What the helper answers to `get`, in git's credential protocol.
    pub(crate) fn answer(&self) -> Vec<u8> {
        format!("username={}\npassword={}\n", self.username, self.password).into_bytes()
    }
}

/// The value of `credential.helper` that starts the helper `sf` with the
/// pipe at the descriptor `fd`: a snippet for the shell, which git runs with
/// the action after it. The path is quoted for the shell.
pub(crate) fn helper(sf: &Path, fd: i32) -> OsString {
    let mut value = b"!'".to_vec();
    for &byte in sf.as_os_str().as_bytes() {
        if byte == b'\'' {
            value.extend_from_slice(b"'\\''");
        } else {
            value.push(byte);
        }
    }
    value.extend_from_slice(format!("' {SUBCOMMAND} {fd}").as_bytes());
    OsStr::from_bytes(&value).to_owned()
}

/// Runs the helper with the arguments that follow the subcommand: `<fd>
/// <action>`. For `get` it copies what the descriptor `fd` holds to stdout;
/// for any other action, `store` and `erase` among them, it does nothing.
/// It reads its stdin, git's description of the request, to its end
/// whatever the action.
pub fn run(args: Vec<OsString>) -> ExitCode {
    let answered = answer(
        &args,
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
    );
    match answered {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // The message names a descriptor or an error, never the answer.
            eprintln!("sf {SUBCOMMAND}: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The helper of [`run`], with git's request on `request` and the answer
/// written to `out`.
fn answer(args: &[OsString], request: &mut impl Read, out: &mut impl Write) -> Result<(), String> {
    let [fd, action] = args else {
        return Err("expects `<fd> <action>`".to_owned());
    };
    let fd: u32 = fd
        .to_str()
        .and_then(|fd| fd.parse().ok())
        .ok_or_else(|| format!("{fd:?} is no descriptor"))?;
    let mut read = Vec::new();
    request
        .read_to_end(&mut read)
        .map_err(|error| format!("cannot read the request: {error}"))?;
    if action != "get" {
        return Ok(());
    }
    // `/dev/fd/<n>` opens the pipe again, on Linux and on macOS alike.
    let path = format!("/dev/fd/{fd}");
    let mut answer = Vec::new();
    std::fs::File::open(&path)
        .and_then(|mut pipe| pipe.read_to_end(&mut answer))
        .map_err(|error| format!("cannot read {path}: {error}"))?;
    out.write_all(&answer)
        .and_then(|()| out.flush())
        .map_err(|error| format!("cannot write the answer: {error}"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use std::ffi::OsString;
    use std::os::fd::AsRawFd as _;

    use super::{Credential, answer, helper, run};

    #[test]
    fn a_credential_holds_no_line_break_and_shows_no_password() {
        assert!(Credential::new("x-access-token", "ghs_abc").is_ok());
        for (user, password) in [
            ("", "p"),
            ("u", ""),
            ("u\n", "p"),
            ("u", "p\nusername=x"),
            ("u", "p\r"),
            ("u", "p\0"),
        ] {
            assert!(
                Credential::new(user, password).is_err(),
                "{user:?} {password:?}"
            );
        }
        let credential = Credential::new("x-access-token", "ghs_secret").unwrap();
        let debug = format!("{credential:?}");
        assert!(debug.contains("x-access-token"), "{debug}");
        assert!(!debug.contains("ghs_secret"), "{debug}");
        assert_eq!(
            credential.answer(),
            b"username=x-access-token\npassword=ghs_secret\n"
        );
    }

    #[test]
    fn the_helper_is_a_snippet_that_quotes_the_path() {
        assert_eq!(
            helper(Path::new("/usr/bin/sf"), 9),
            "!'/usr/bin/sf' __credential 9"
        );
        assert_eq!(
            helper(Path::new("/opt/it's here/sf"), 3),
            "!'/opt/it'\\''s here/sf' __credential 3"
        );
    }

    /// The helper's answer to `action`, with a pipe that holds `held` at
    /// the descriptor it is given.
    fn answered(action: &str, held: &[u8]) -> Result<Vec<u8>, String> {
        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut writer, held).unwrap();
        drop(writer);
        let args: Vec<OsString> = vec![reader.as_raw_fd().to_string().into(), action.into()];
        let mut out = Vec::new();
        answer(
            &args,
            &mut &b"protocol=https\nhost=github.com\n"[..],
            &mut out,
        )?;
        Ok(out)
    }

    #[test]
    fn the_helper_answers_get_from_the_pipe_and_nothing_else() {
        let held = b"username=x-access-token\npassword=ghs_secret\n";
        assert_eq!(answered("get", held).unwrap(), held);
        assert_eq!(answered("store", held).unwrap(), b"");
        assert_eq!(answered("erase", held).unwrap(), b"");
    }

    #[test]
    fn the_helper_refuses_arguments_that_name_no_descriptor() {
        let mut out = Vec::new();
        for args in [vec![], vec!["get".into()], vec!["x".into(), "get".into()]] {
            assert!(answer(&args, &mut &b""[..], &mut out).is_err(), "{args:?}");
        }
        assert!(answer(&["999999".into(), "get".into()], &mut &b""[..], &mut out).is_err());
        assert_eq!(out, b"");
        let failed = run(Vec::new());
        assert_eq!(
            format!("{failed:?}"),
            format!("{:?}", std::process::ExitCode::FAILURE)
        );
    }
}
