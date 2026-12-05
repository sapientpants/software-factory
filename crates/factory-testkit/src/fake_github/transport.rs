//! The Git transport of `fake-github`: git's smart HTTP protocol for a
//! repository that a test gave a bare repository ([`super::FakeGitHub::attach_git`]),
//! served by `git http-backend` over that repository (19.4).
//!
//! As on GitHub for a public repository, a fetch needs no credential, and a
//! push needs an installation token of the repository whose installation
//! holds `contents: write`, which git sends as the password of HTTP Basic
//! authentication. A push without one is answered `401` with a
//! `WWW-Authenticate` header, which makes git ask its credential helper
//! (13.5). A push that the test asked to refuse ([`super::FakeGitHub::refuse_push`])
//! meets a `pre-receive` hook, which prints the lines that the test gave and
//! refuses it, as a rule of GitHub's does (GH-22).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_proc::{Command, Line};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::{HeaderMap, Method, Response, StatusCode};
use tokio::io::AsyncWriteExt as _;

use super::Answer;

/// The services of the transport, by the last part of the path.
const PATHS: [&str; 3] = ["info/refs", "git-upload-pack", "git-receive-pack"];

/// A request of the transport: the repository, `owner/repo`, and the part
/// of the path after `owner/repo.git/`.
pub(super) struct Route {
    pub(super) repository: String,
    pub(super) rest: String,
}

impl Route {
    /// The route of `path`, where it is one of the transport's.
    pub(super) fn of(path: &str) -> Option<Self> {
        let path = path.split('?').next()?;
        let mut parts = path.trim_start_matches('/').splitn(3, '/');
        let (owner, repo, rest) = (parts.next()?, parts.next()?, parts.next()?);
        let repo = repo.strip_suffix(".git")?;
        PATHS.contains(&rest).then(|| Self {
            repository: format!("{owner}/{repo}"),
            rest: rest.to_owned(),
        })
    }

    /// Whether the request is part of a push.
    pub(super) fn pushes(&self, query: &str) -> bool {
        self.rest == "git-receive-pack" || query.contains("service=git-receive-pack")
    }
}

/// The password of the Basic credential of `headers`, where there is one.
pub(super) fn password(headers: &HeaderMap) -> Option<String> {
    let value = headers
        .get(hyper::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Basic ")?;
    let decoded = String::from_utf8(STANDARD.decode(value).ok()?).ok()?;
    let (_, password) = decoded.split_once(':')?;
    Some(password.to_owned())
}

/// The answer that asks git for a credential.
pub(super) fn challenge() -> Answer {
    let mut response = Response::new(Full::new(Bytes::from_static(b"Unauthorized\n")));
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response.headers_mut().insert(
        hyper::header::WWW_AUTHENTICATE,
        hyper::header::HeaderValue::from_static("Basic realm=\"GitHub\""),
    );
    response
}

/// What one request of the transport is served with.
pub(super) struct Served<'a> {
    pub(super) git: &'a Path,
    pub(super) bare: &'a Path,
    pub(super) method: &'a Method,
    pub(super) rest: &'a str,
    pub(super) query: &'a str,
    pub(super) headers: &'a HeaderMap,
    /// The account that pushes, for `http-backend`, which serves a push
    /// only to a user it is told of.
    pub(super) user: Option<&'a str>,
    pub(super) body: Bytes,
}

/// Serves the request with `git http-backend` over the bare repository, as
/// a CGI program.
pub(super) async fn serve(served: Served<'_>) -> Answer {
    match backend(served).await {
        Ok(answer) => answer,
        Err(error) => {
            let mut response = Response::new(Full::new(Bytes::from(error)));
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            response
        }
    }
}

async fn backend(served: Served<'_>) -> Result<Answer, String> {
    let root = served
        .bare
        .parent()
        .ok_or("the bare repository has no parent")?;
    let name = served
        .bare
        .file_name()
        .ok_or("the bare repository has no name")?;
    let header = |name: &hyper::header::HeaderName| {
        served
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let mut command = Command::new(served.git);
    command
        .arg("http-backend")
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env(
            "PATH_INFO",
            format!("/{}/{}", name.to_string_lossy(), served.rest),
        )
        .env("REQUEST_METHOD", served.method.as_str())
        .env("QUERY_STRING", served.query)
        .env("CONTENT_TYPE", header(&hyper::header::CONTENT_TYPE))
        .env("CONTENT_LENGTH", served.body.len().to_string())
        .env("REMOTE_ADDR", "127.0.0.1")
        .stdin_piped()
        .raw_stdout();
    // Empty where the request names no encoding, which `http-backend`
    // reads as none.
    command.env(
        "HTTP_CONTENT_ENCODING",
        header(&hyper::header::CONTENT_ENCODING),
    );
    if let Some(user) = served.user {
        command.env("REMOTE_USER", user);
    }
    let mut process = command
        .spawn(tokio::io::sink())
        .await
        .map_err(|error| error.to_string())?;
    if let Some(mut stdin) = process.take_stdin() {
        // `http-backend` reads the whole body before it answers.
        stdin
            .write_all(&served.body)
            .await
            .map_err(|error| error.to_string())?;
    }
    let mut output = Vec::new();
    while let Some(line) = process
        .next_line()
        .await
        .map_err(|error| error.to_string())?
    {
        if let Line::Bytes(chunk) = line {
            output.extend_from_slice(&chunk);
        }
    }
    process.wait().await.map_err(|error| error.to_string())?;
    response(&output)
}

/// The HTTP response of the CGI output `output`: its headers up to the
/// first blank line, which `http-backend` ends with CRLF, a `Status` among
/// them, and the body after it.
fn response(output: &[u8]) -> Result<Answer, String> {
    let end = output
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("the CGI output has no end of its headers")?;
    let head = String::from_utf8_lossy(output.get(..end).unwrap_or_default());
    let body = output.get(end + 4..).unwrap_or_default().to_vec();
    let mut response = Response::new(Full::new(Bytes::from(body)));
    for line in head.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            let code = value.split(' ').next().and_then(|code| code.parse().ok());
            *response.status_mut() = code
                .and_then(|code| StatusCode::from_u16(code).ok())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        } else if let (Ok(name), Ok(value)) = (
            hyper::header::HeaderName::from_bytes(name.as_bytes()),
            hyper::header::HeaderValue::from_str(value),
        ) {
            response.headers_mut().append(name, value);
        }
    }
    Ok(response)
}

/// Writes a `pre-receive` hook into `bare` that refuses the next push with
/// `lines` on its stderr, which git prints as the remote's, and then
/// removes itself.
pub(super) fn refuse_next_push(bare: &Path, lines: &[&str]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let quoted: Vec<String> = lines
        .iter()
        .map(|line| format!("'{}'", line.replace('\'', "'\\''")))
        .collect();
    let script = format!(
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' {} >&2\nrm -f \"$0\"\nexit 1\n",
        quoted.join(" ")
    );
    let hooks: PathBuf = bare.join("hooks");
    std::fs::create_dir_all(&hooks)?;
    let hook = hooks.join("pre-receive");
    std::fs::write(&hook, script)?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
}
