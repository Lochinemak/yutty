//! Snippets as the desktop saves them (collection `snippets`,
//! docs/protocol/snippets.md), and the bytes a terminal is sent to run one.

use serde_json::{Map, Value};

use crate::crdt::materialize::materialize_entities;
use crate::crdt::model::State;
use crate::json::js_trim;

#[derive(Debug, Clone, PartialEq)]
pub struct Snippet {
    pub id: String,
    pub label: String,
    pub command: String,
    pub package: Option<String>,
    pub tags: Vec<String>,
    pub description: Option<String>,
    /// Paste without pressing Enter.
    pub no_auto_run: bool,
    /// Several lines are typed one at a time, 250 ms apart, instead of
    /// pasted as one block.
    pub line_delay: bool,
    /// A script for the desktop's automation engine, not text to type.
    pub script: bool,
}

fn s<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str)
}

fn snippet(o: &Map<String, Value>) -> Option<Snippet> {
    let id = s(o, "id").filter(|i| !i.is_empty())?.to_string();
    let command = s(o, "command").unwrap_or_default().to_string();
    let label = s(o, "label").unwrap_or_default().to_string();
    Some(Snippet {
        id,
        label,
        command,
        package: s(o, "package").map(js_trim).filter(|p| !p.is_empty()).map(String::from),
        tags: o
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default(),
        description: s(o, "description").map(js_trim).filter(|d| !d.is_empty()).map(String::from),
        no_auto_run: o.get("noAutoRun").and_then(Value::as_bool) == Some(true),
        line_delay: s(o, "multiLineRunMode") == Some("lineDelay"),
        script: s(o, "kind") == Some("script"),
    })
}

/// Every snippet, in the vault's order (the picker sorts and filters).
pub fn snippets(state: &State) -> Vec<Snippet> {
    materialize_entities(state.collections.get("snippets")).iter().filter_map(snippet).collect()
}

/// CRLF and lone CR become LF, as for anything pasted into a terminal.
fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// How to type a snippet: one write, or several (each ending in `\r`) with
/// a pause between them. `bracketed` is whether the terminal has bracketed
/// paste on.
pub fn run_writes(sn: &Snippet, bracketed: bool) -> Vec<String> {
    let mut data = normalize(&sn.command);
    let auto_run = !sn.no_auto_run;
    // Typed line by line only when several lines would be submitted.
    let body = data.strip_suffix('\n').unwrap_or(&data);
    if auto_run && sn.line_delay && body.contains('\n') {
        data.push('\r');
        return split_lines(&data);
    }
    // A block kept in the shell's input buffer, so a running command
    // cannot eat later lines as input; Enter goes outside the markers.
    if bracketed && data.contains('\n') {
        data = format!("\x1b[200~{data}\x1b[201~");
    }
    if auto_run {
        data.push('\r');
    }
    vec![data]
}

/// Every line break ends a write with `\r`; a last partial line is kept as
/// it is.
fn split_lines(data: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    let mut chars = data.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            line.push('\r');
            out.push(std::mem::take(&mut line));
        } else {
            line.push(c);
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sn(command: &str, no_auto_run: bool, line_delay: bool) -> Snippet {
        Snippet {
            id: "s".into(),
            label: "l".into(),
            command: command.into(),
            package: None,
            tags: vec![],
            description: None,
            no_auto_run,
            line_delay,
            script: false,
        }
    }

    #[test]
    fn single_lines_are_typed_and_submitted() {
        assert_eq!(run_writes(&sn("ls -la", false, false), true), vec!["ls -la\r"]);
        assert_eq!(run_writes(&sn("ls -la", true, false), true), vec!["ls -la"]);
        // A trailing newline still counts as one line.
        assert_eq!(run_writes(&sn("ls\r\n", false, true), false), vec!["ls\n\r"]);
    }

    #[test]
    fn blocks_are_bracketed_when_the_terminal_allows() {
        let block = sn("cd /tmp\r\nls", false, false);
        assert_eq!(run_writes(&block, true), vec!["\x1b[200~cd /tmp\nls\x1b[201~\r"]);
        assert_eq!(run_writes(&block, false), vec!["cd /tmp\nls\r"]);
        let pasted = sn("a\nb", true, false);
        assert_eq!(run_writes(&pasted, true), vec!["\x1b[200~a\nb\x1b[201~"]);
    }

    #[test]
    fn line_delay_types_one_line_at_a_time() {
        assert_eq!(run_writes(&sn("a\nb\r\nc", false, true), true), vec!["a\r", "b\r", "c\r"]);
        // Without auto-run there is nothing to pace.
        assert_eq!(run_writes(&sn("a\nb", true, true), true), vec!["\x1b[200~a\nb\x1b[201~"]);
        assert_eq!(split_lines("\n\n"), vec!["\r", "\r"]);
        assert_eq!(split_lines(""), vec![""]);
    }
}
