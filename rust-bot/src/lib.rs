pub mod drova;
pub mod export;
pub mod geoip;
pub mod migration;
pub mod release;
pub mod store;
pub mod view;

pub fn command<'a>(text: &'a str, username: &str) -> Option<(&'a str, &'a str)> {
    let text = text.strip_prefix('/')?;
    let (word, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let name = match word.split_once('@') {
        Some((name, target)) if !target.is_empty() && target.eq_ignore_ascii_case(username) => name,
        Some(_) => return None,
        None => word,
    };
    (!name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .then_some((name, args.trim()))
}
