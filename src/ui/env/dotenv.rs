//! A project's `.env`: read one key, or set a few keys in place. The file holds secrets, so
//! nothing here returns or logs more than the keys it is asked for.

/// One `KEY=value` line: the key and the byte range of its value (quotes included).
struct Assign<'a> {
    key: &'a str,
    start: usize,
    end: usize,
    /// The quote of a value that continues on the next lines.
    open: Option<char>,
}

fn closing(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if c == quote && !escaped {
            return Some(i);
        }
        escaped = quote == '"' && c == '\\' && !escaped;
    }
    None
}

fn assignment(line: &str) -> Option<Assign<'_>> {
    let body = line.trim_start_matches(['\u{feff}', ' ', '\t']);
    let mut at = line.len() - body.len();
    if let Some(rest) = body.strip_prefix("export ") {
        at += body.len() - rest.len();
    }
    let rest = &line[at..];
    let eq = rest.find('=')?;
    let key = rest[..eq].trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
        return None;
    }
    let after = &rest[eq + 1..];
    let start = at + eq + 1 + (after.len() - after.trim_start_matches([' ', '\t']).len());
    let value = &line[start..];
    let (len, open) = match value.chars().next() {
        Some(q @ ('"' | '\'')) => match closing(&value[1..], q) {
            Some(i) => (i + 2, None),
            None => (value.len(), Some(q)),
        },
        // An unquoted value ends at ` #` (an inline comment) or at trailing blanks.
        _ => (value.find(" #").or_else(|| value.find("\t#")).unwrap_or(value.len()), None),
    };
    let end = start + value[..len].trim_end().len();
    Some(Assign { key, start, end, open })
}

/// Lines without their `\n`, each with whether it ended in `\r`.
fn lines(text: &str) -> impl Iterator<Item = (&str, bool)> {
    text.split('\n').map(|l| match l.strip_suffix('\r') {
        Some(l) => (l, true),
        None => (l, false),
    })
}

/// The value of `key` without quotes; the last assignment wins, as in dotenv.
pub fn get(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    let mut quote: Option<char> = None;
    for (line, _) in lines(text) {
        if let Some(q) = quote {
            if closing(line, q).is_some() {
                quote = None;
            }
            continue;
        }
        let Some(a) = assignment(line) else { continue };
        quote = a.open;
        if a.key == key {
            let v = &line[a.start..a.end];
            let unquoted = v.len() >= 2 && (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\''));
            found = Some(if unquoted { &v[1..v.len() - 1] } else { v }.to_string());
        }
    }
    found
}

/// `text` with each `(key, value)` set: an assignment is rewritten where it stands (keeping
/// `export `, the spacing around `=` and an inline comment), a missing key is appended. Every
/// other line, comment and line ending stays as it was.
pub fn set(text: &str, pairs: &[(&str, &str)]) -> String {
    let crlf = text.contains("\r\n");
    let mut done = vec![false; pairs.len()];
    let mut out: Vec<String> = Vec::new();
    // Inside a multi-line quoted value: (quote, drop the lines because the key was replaced).
    let mut quote: Option<(char, bool)> = None;
    for (line, cr) in lines(text) {
        let end = if cr { "\r" } else { "" };
        if let Some((q, drop)) = quote {
            if closing(line, q).is_some() {
                quote = None;
            }
            if !drop {
                out.push(format!("{line}{end}"));
            }
            continue;
        }
        match assignment(line).map(|a| (pairs.iter().position(|(k, _)| *k == a.key), a)) {
            Some((Some(i), a)) => {
                done[i] = true;
                quote = a.open.map(|q| (q, true));
                let rest = if a.open.is_some() { "" } else { &line[a.end..] };
                out.push(format!("{}{}{rest}{end}", &line[..a.start], pairs[i].1));
            }
            other => {
                quote = other.and_then(|(_, a)| a.open).map(|q| (q, false));
                out.push(format!("{line}{end}"));
            }
        }
    }
    let mut text = out.join("\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    for ((key, value), _) in pairs.iter().zip(&done).filter(|(_, done)| !**done) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(eol);
        }
        text.push_str(&format!("{key}={value}{eol}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_in_place() {
        let text = "# mail\nAPP_KEY=base64:secret==\nMAIL_MAILER=log\nexport MAIL_HOST=\"smtp.example.com\" # provider\nMAIL_PORT = 2525\nMAIL_PASSWORD='p#ss word'\n\nREDIS_HOST=127.0.0.1\n";
        let out = set(text, &[("MAIL_MAILER", "smtp"), ("MAIL_HOST", "127.0.0.1"), ("MAIL_PORT", "1025"), ("MAIL_PASSWORD", "null"), ("MAIL_ENCRYPTION", "null")]);
        assert_eq!(
            out,
            "# mail\nAPP_KEY=base64:secret==\nMAIL_MAILER=smtp\nexport MAIL_HOST=127.0.0.1 # provider\nMAIL_PORT = 1025\nMAIL_PASSWORD=null\n\nREDIS_HOST=127.0.0.1\nMAIL_ENCRYPTION=null\n"
        );
        assert_eq!(get(&out, "MAIL_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get(text, "MAIL_PASSWORD").as_deref(), Some("p#ss word"));
        assert_eq!(get(text, "MAIL_HOST").as_deref(), Some("smtp.example.com"));
        assert_eq!(get(text, "MAIL_FROM"), None);
        // Setting what is already there changes nothing.
        assert_eq!(set(&out, &[("MAIL_PORT", "1025")]), out);
    }

    #[test]
    fn crlf_and_missing_keys() {
        let text = "APP_NAME=Shop\r\nAPP_DEBUG=true\r\n#MAIL_HOST=old\r\nemail.protocol = mail";
        let out = set(text, &[("email.protocol", "smtp"), ("email.SMTPHost", "127.0.0.1"), ("email.SMTPPort", "1025")]);
        assert_eq!(out, "APP_NAME=Shop\r\nAPP_DEBUG=true\r\n#MAIL_HOST=old\r\nemail.protocol = smtp\r\nemail.SMTPHost=127.0.0.1\r\nemail.SMTPPort=1025\r\n");
        assert_eq!(get(&out, "APP_DEBUG").as_deref(), Some("true"));
        // A commented-out key is not a value.
        assert_eq!(get(&out, "MAIL_HOST"), None);
        // An empty file gets the keys, a file without a final newline gets one first.
        assert_eq!(set("", &[("A", "1")]), "A=1\n");
        assert_eq!(set("B=2", &[("A", "1")]), "B=2\nA=1\n");
    }

    #[test]
    fn multiline_values_and_bom() {
        let text = "\u{feff}APP_DEBUG=false\nKEY=\"-----BEGIN\nMAIL_HOST=inside the key\n-----END\"\nMAIL_HOST=smtp.x\nCERT=\"a\nb\"\n";
        assert_eq!(get(text, "APP_DEBUG").as_deref(), Some("false"));
        assert_eq!(get(text, "MAIL_HOST").as_deref(), Some("smtp.x"));
        let out = set(text, &[("MAIL_HOST", "127.0.0.1"), ("CERT", "null")]);
        assert_eq!(out, "\u{feff}APP_DEBUG=false\nKEY=\"-----BEGIN\nMAIL_HOST=inside the key\n-----END\"\nMAIL_HOST=127.0.0.1\nCERT=null\n");
        // Duplicates are all set: the last one wins in dotenv.
        assert_eq!(set("A=1\nA=2\n", &[("A", "3")]), "A=3\nA=3\n");
    }
}
