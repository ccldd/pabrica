//! The method table, generated from `Command`, and the embedded `docs/api.md`. Owned by S9.

pub use pabrica_core::MethodInfo;

/// `docs/api.md`, printed by `pabrica api docs`.
pub const API_DOCS: &str = include_str!("../../../docs/api.md");

/// Name and one-line help for every method.
pub fn method_table() -> &'static [MethodInfo] {
    pabrica_core::Command::METHODS
}

/// The `docs/api.md` section for one method, as `pabrica api help <method>` prints it.
pub fn method_help(name: &str) -> Option<String> {
    let heading = format!("#### `{name}`");
    let mut lines = API_DOCS.lines().skip_while(|l| l.trim_end() != heading);
    let first = lines.next()?;
    let body: Vec<&str> = lines
        .take_while(|l| !l.starts_with("#### ") && !l.starts_with("### ") && !l.starts_with("<!--"))
        .collect();
    Some(
        format!("{first}\n{}", body.join("\n"))
            .trim_end()
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_has_help() {
        for m in method_table() {
            let help = method_help(m.name).unwrap_or_default();
            assert!(help.contains(m.help), "no help section for {}", m.name);
        }
        assert!(method_help("no.such").is_none());
    }
}
