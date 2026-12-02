use std::fs;
use std::path::Path;

const DEFAULT_EXTENSIONS: [&str; 10] = [
    "curl",
    "fileinfo",
    "gd",
    "intl",
    "mbstring",
    "openssl",
    "pdo_mysql",
    "mysqli",
    "zip",
    "sodium",
];

pub fn prepare(php_dir: &Path) -> Result<(), String> {
    let ini = php_dir.join("php.ini");
    let mut text = if ini.is_file() {
        fs::read_to_string(&ini).map_err(|e| format!("Could not read php.ini: {e}"))?
    } else {
        let dev = php_dir.join("php.ini-development");
        let text = fs::read_to_string(&dev)
            .map_err(|e| format!("Could not read {}: {e}", dev.display()))?;
        set_value(&text, "extension_dir", "\"ext\"")
    };
    for name in DEFAULT_EXTENSIONS {
        if php_dir
            .join("ext")
            .join(format!("php_{name}.dll"))
            .is_file()
        {
            text = set_extension(&text, name, true);
        }
    }
    fs::write(&ini, text).map_err(|e| format!("Could not write php.ini: {e}"))
}

fn eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn line_body(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn parse_extension(line: &str) -> Option<(String, bool)> {
    let trimmed = line.trim();
    // `;extension=x` is a disabled extension; `;   extension=x` is php.ini's own doc example.
    let (enabled, rest) = match trimmed.strip_prefix(';') {
        Some(rest) => (false, rest),
        None => (true, trimmed),
    };
    let value = rest.strip_prefix("extension=")?.trim();
    let value = value.trim_matches('"').trim();
    if value.is_empty() {
        return None;
    }
    let mut name = value.to_ascii_lowercase();
    if let Some(stripped) = name.strip_suffix(".dll") {
        name = stripped.to_string();
    }
    if let Some(stripped) = name.strip_prefix("php_") {
        name = stripped.to_string();
    }
    Some((name, enabled))
}

pub fn extensions(text: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for line in text.lines() {
        if let Some((name, enabled)) = parse_extension(line) {
            if !out.iter().any(|(existing, _)| existing == &name) {
                out.push((name, enabled));
            }
        }
    }
    out
}

pub fn set_extension(text: &str, name: &str, on: bool) -> String {
    let mut found = false;
    let mut out = String::with_capacity(text.len() + 32);
    for line in text.split_inclusive('\n') {
        if parse_extension(line).is_some_and(|(n, _)| n == name) {
            found = true;
            let body = line_body(line);
            let ending = &line[body.len()..];
            if on {
                if let Some(pos) = body.find("extension=") {
                    let before = &body[..pos];
                    let cleaned = match before.rfind(';') {
                        Some(at) => format!("{}{}", &before[..at], &before[at + 1..]),
                        None => before.to_string(),
                    };
                    out.push_str(&cleaned);
                    out.push_str(&body[pos..]);
                    out.push_str(ending);
                    continue;
                }
            } else if let Some(pos) = body.find("extension=") {
                if !body[..pos].contains(';') {
                    out.push_str(&body[..pos]);
                    out.push(';');
                    out.push_str(&body[pos..]);
                    out.push_str(ending);
                    continue;
                }
            }
            out.push_str(line);
            continue;
        }
        out.push_str(line);
    }
    if found {
        return out;
    }
    if !on {
        return text.to_string();
    }
    let newline = format!("extension={name}{}", eol(text));
    let mut insert_at: Option<usize> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if parse_extension(line).is_some() {
            insert_at = Some(offset + line.len());
        }
        offset += line.len();
    }
    match insert_at {
        Some(at) => {
            let mut result = String::with_capacity(text.len() + newline.len());
            result.push_str(&text[..at]);
            if !text[..at].ends_with('\n') {
                result.push_str(eol(text));
            }
            result.push_str(&newline);
            result.push_str(&text[at..]);
            result
        }
        None => {
            let mut result = text.to_string();
            if !result.is_empty() && !result.ends_with('\n') {
                result.push_str(eol(text));
            }
            result.push_str(&newline);
            result
        }
    }
}

pub fn get_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(';') {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim().trim_matches('"');
        return Some(value.to_string());
    }
    None
}

pub fn set_value(text: &str, key: &str, value: &str) -> String {
    let newline = eol(text);
    let wanted = format!("{key} = {value}");
    let mut found = false;
    let mut out = String::with_capacity(text.len() + wanted.len() + 2);
    for line in text.split_inclusive('\n') {
        let body = line_body(line);
        let ending = &line[body.len()..];
        let trimmed = body.trim();
        let matches = !trimmed.starts_with(';')
            && trimmed
                .strip_prefix(key)
                .map(|rest| rest.trim_start().starts_with('='))
                .unwrap_or(false);
        if matches && !found {
            found = true;
            out.push_str(&wanted);
            out.push_str(ending);
        } else {
            out.push_str(line);
        }
    }
    if found {
        return out;
    }
    let mut result = out;
    if !result.is_empty() && !result.ends_with('\n') {
        result.push_str(newline);
    }
    result.push_str(&wanted);
    result.push_str(newline);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_keeps_crlf() {
        assert_eq!(
            set_extension("a=1\r\n;extension=gd\r\n", "gd", true),
            "a=1\r\nextension=gd\r\n"
        );
    }

    #[test]
    fn doc_example_untouched() {
        let ini = ";   extension=mysqli\n;extension=mysqli\n";
        assert_eq!(set_extension(ini, "mysqli", true), ";   extension=mysqli\nextension=mysqli\n");
    }

    #[test]
    fn dll_form() {
        assert_eq!(
            extensions("extension=php_curl.dll\n"),
            vec![("curl".to_string(), true)]
        );
    }

    #[test]
    fn set_value_adds() {
        assert!(set_value("", "memory_limit", "512M").contains("memory_limit = 512M"));
    }

    #[test]
    fn get_value_skips_unrelated_lines() {
        let text = "engine = On\nextension_dir = \"C:/php/ext\"\nmemory_limit = 512M\n";
        assert_eq!(get_value(text, "extension_dir").as_deref(), Some("C:/php/ext"));
        assert_eq!(get_value(text, "memory_limit_broken"), None);
    }
}
