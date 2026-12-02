//! How `fake-github` renders the body of a comment as `bodyHTML`: the part
//! of GitHub's rendering that probe P-15 observed, written from its record
//! and from the HTML it kept, and from nothing of the encoder's.
//!
//! - A fenced block, opened by a line of three backticks or more and closed
//!   by a line of at least as many, is a `<pre>` whose text links nothing.
//!   A block that is not closed runs to the end of the body.
//! - Every other run of lines is a paragraph. In it, as in Markdown, a
//!   backslash before ASCII punctuation and a character reference stand for
//!   the character, before anything is looked for: `\@`, `&#64;`, `&#x40;`
//!   and `&commat;` are each an `@`.
//! - A live mention is an `@` that no letter or digit precedes, with a login
//!   after it: a `user-mention` link.
//! - A live reference is a `#` and digits that no letter or digit precedes,
//!   `owner/repo#<digits>`, `GH-<digits>` in any letter case that no letter
//!   or digit precedes, and the path `owner/repo/issues/<digits>` or
//!   `owner/repo/pull/<digits>` wherever it stands, its scheme and host
//!   left outside the link: an `issue-link` link.
//! - A URL, `http://` or `https://` up to the next white space, is one
//!   link whatever it holds. It is an `issue-link` only where it is that of
//!   an issue or a pull request on `github.com` and nothing more, and
//!   otherwise a link of no class: P-15 saw a URL that a zero-width space
//!   broke after its host stay a link and refer to nothing. A full stop, a
//!   comma and the like at its end are left out of it.
//!
//! A zero-width space is no letter, no digit and no part of a login or a
//! number, so where one stands after the `@`, the `#`, the hyphen or the last
//! slash nothing is linked, as P-15 saw. GitHub links a reference only to an
//! issue or a pull request that exists, which the fake does not check. Code
//! spans, lists and every other construct of Markdown are not rendered.

/// The HTML of `body`, a comment on an issue of `repository`, `owner/repo`.
pub(super) fn body_html(body: &str, repository: &str) -> String {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut lines = body.split('\n').map(|line| line.trim_end_matches('\r'));
    while let Some(line) = lines.next() {
        if let Some((run, info)) = opening(line) {
            flush(&mut paragraph, &mut blocks, repository);
            let content: Vec<&str> = lines
                .by_ref()
                .take_while(|line| !closes(line, run))
                .collect();
            blocks.push(fenced(&content.join("\n"), info));
        } else if line.trim().is_empty() {
            flush(&mut paragraph, &mut blocks, repository);
        } else {
            paragraph.push(line);
        }
    }
    flush(&mut paragraph, &mut blocks, repository);
    blocks.join("\n")
}

/// The length of the run of backticks that opens a fence, and its info
/// string, where `line` opens one.
fn opening(line: &str) -> Option<(usize, &str)> {
    let run = line.len() - line.trim_start_matches('`').len();
    let info = &line[run..];
    (run >= 3 && !info.contains('`')).then_some((run, info.trim()))
}

/// Whether `line` closes a fence that a run of `run` backticks opened.
fn closes(line: &str, run: usize) -> bool {
    let line = line.trim();
    line.len() >= run && line.bytes().all(|byte| byte == b'`')
}

/// The HTML of a fenced block of `content`, whose info string is `info`.
fn fenced(content: &str, info: &str) -> String {
    let text = escape(content);
    let lang = if info.is_empty() {
        String::new()
    } else {
        format!(" lang=\"{}\"", escape(info))
    };
    format!(
        "<div class=\"snippet-clipboard-content notranslate position-relative overflow-auto\" \
         data-snippet-clipboard-copy-content=\"{text}\"><pre{lang} class=\"notranslate\">\
         <code class=\"notranslate\">{text}\n</code></pre></div>"
    )
}

/// Renders the lines of `paragraph` into `blocks` as a paragraph, and
/// empties it.
fn flush(paragraph: &mut Vec<&str>, blocks: &mut Vec<String>, repository: &str) {
    if paragraph.is_empty() {
        return;
    }
    let text = decode(&paragraph.join("\n"));
    blocks.push(format!("<p dir=\"auto\">{}</p>", linked(&text, repository)));
    paragraph.clear();
}

/// The text with each backslash escape and character reference replaced by
/// the character it stands for.
fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    // The characters before `until` were taken into one before them.
    let mut until = 0;
    for (at, first) in text.char_indices() {
        if at < until {
            continue;
        }
        let rest = &text[at..];
        let next = rest.chars().nth(1).filter(char::is_ascii_punctuation);
        if let (Some(next), '\\') = (next, first) {
            decoded.push(next);
            until = at + 2;
        } else if first == '&'
            && let Some((character, length)) = reference(rest)
        {
            decoded.push(character);
            until = at + length;
        } else {
            decoded.push(first);
        }
    }
    decoded
}

/// The character of the character reference at the start of `text`, and
/// its length.
fn reference(text: &str) -> Option<(char, usize)> {
    let end = text.find(';')?;
    let name = &text[1..end];
    let character = if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None if number.bytes().all(|byte| byte.is_ascii_digit()) => number.parse().ok()?,
            None => return None,
        };
        char::from_u32(code)?
    } else {
        match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "commat" => '@',
            "num" => '#',
            _ => return None,
        }
    };
    Some((character, end + 1))
}

/// Whether the byte is part of a word, before which a mention or a
/// reference is not one.
fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whether the byte is part of an owner's or a repository's name.
fn name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"._-".contains(&byte)
}

/// The end of the run of bytes `of` that starts at `from`.
fn run(bytes: &[u8], from: usize, of: impl Fn(u8) -> bool) -> usize {
    from + bytes
        .get(from..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| of(**byte))
        .count()
}

/// A live link that starts at `at`: its end, its class and its address.
fn link_at(text: &str, at: usize, repository: &str) -> Option<(usize, &'static str, String)> {
    let bytes = text.as_bytes();
    let after = |byte: Option<&u8>| byte.is_none_or(|byte| !word(*byte));
    let free = at == 0 || after(bytes.get(at - 1));
    let digits = |from: usize| {
        Some(run(bytes, from, |byte| byte.is_ascii_digit())).filter(|end| *end > from)
    };
    let issue =
        |repository: &str, number: &str| format!("https://github.com/{repository}/issues/{number}");
    // `owner/repo` and what follows it, at the start of a name.
    if at == 0 || !name(bytes[at - 1]) {
        let owner = run(bytes, at, name);
        let repo = run(bytes, owner + 1, name);
        if owner > at && bytes.get(owner) == Some(&b'/') && repo > owner + 1 {
            let full = &text[at..repo];
            let rest = &text[repo..];
            for (segment, kind) in [("/issues/", "issues"), ("/pull/", "pull")] {
                let start = repo + segment.len();
                if rest.starts_with(segment)
                    && let Some(end) = digits(start)
                {
                    let number = &text[start..end];
                    let address = format!("https://github.com/{full}/{kind}/{number}");
                    return Some((end, "issue-link", address));
                }
            }
            if rest.starts_with('#')
                && let Some(end) = digits(repo + 1)
            {
                return Some((end, "issue-link", issue(full, &text[repo + 1..end])));
            }
        }
    }
    if !free {
        return None;
    }
    if let Some(end) = url_at(text, at) {
        let url = &text[at..end];
        let path = url
            .strip_prefix("https://github.com/")
            .or_else(|| url.strip_prefix("http://github.com/"));
        // A reference at the start of the path makes the URL one, whatever
        // follows it, as `/files` after a pull request.
        let class = path
            .and_then(|path| link_at(path, 0, repository))
            .map_or("", |(_, class, _)| class);
        return Some((end, class, url.to_owned()));
    }
    match bytes[at] {
        b'@' if bytes.get(at + 1).is_some_and(u8::is_ascii_alphanumeric) => {
            let end = run(bytes, at + 1, |byte| {
                byte.is_ascii_alphanumeric() || byte == b'-'
            });
            let login = &text[at + 1..end];
            Some((end, "user-mention", format!("https://github.com/{login}")))
        }
        b'#' => {
            digits(at + 1).map(|end| (end, "issue-link", issue(repository, &text[at + 1..end])))
        }
        b'g' | b'G'
            if bytes
                .get(at..at + 3)
                .is_some_and(|start| start.eq_ignore_ascii_case(b"gh-")) =>
        {
            digits(at + 3).map(|end| (end, "issue-link", issue(repository, &text[at + 3..end])))
        }
        _ => None,
    }
}

/// The end of the URL that starts at `at`, where one does.
fn url_at(text: &str, at: usize) -> Option<usize> {
    let rest = &text[at..];
    if !(rest.starts_with("https://") || rest.starts_with("http://")) {
        return None;
    }
    let length = rest
        .find(|character: char| character.is_ascii_whitespace() || character == '<')
        .unwrap_or(rest.len());
    let trimmed =
        rest[..length].trim_end_matches(['.', ',', ':', ';', '!', '?', ')', '*', '_', '~']);
    Some(at + trimmed.len())
}

/// The text escaped, with each live mention and reference a link.
fn linked(text: &str, repository: &str) -> String {
    let mut html = String::with_capacity(text.len());
    // The characters before `until` are in a link before them.
    let mut until = 0;
    for (at, character) in text.char_indices() {
        if at < until {
            continue;
        }
        if let Some((end, class, address)) = link_at(text, at, repository) {
            let class = match class {
                "user-mention" => " class=\"user-mention notranslate\"",
                "issue-link" => " class=\"issue-link js-issue-link\"",
                _ => "",
            };
            html.push_str(&format!(
                "<a{class} href=\"{}\">{}</a>",
                escape(&address),
                escape(&text[at..end])
            ));
            until = end;
            continue;
        }
        html.push_str(&escape(character.encode_utf8(&mut [0; 4])));
    }
    html
}

/// The text with the characters that HTML reads written as references.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(character),
        }
    }
    escaped
}
