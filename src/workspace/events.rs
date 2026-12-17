//! Read Pi's JSONL print events without exposing reasoning, tool arguments, or results.
use std::{
    fs::File,
    io::{self, BufRead, BufReader},
};

use serde_json::Value;

use crate::live_board::MAX_REQUEST;

const READ_BUDGET: usize = 256 * 1024;
const MAX_EVENT: usize = 2 * 1024 * 1024;

pub(super) struct Events {
    input: BufReader<File>,
    line: Vec<u8>,
    skip_line: bool,
    pub progress: &'static str,
    pub response: Option<String>,
}

impl Events {
    pub fn new(input: File) -> Self {
        Self {
            input: BufReader::new(input),
            line: Vec::new(),
            skip_line: false,
            progress: "Starting Pi…",
            response: None,
        }
    }

    /// The child writes a regular file, so reaching its current end never
    /// blocks the frame loop. Keep incomplete records for the next poll.
    pub fn poll(&mut self) -> io::Result<bool> {
        let mut budget = READ_BUDGET;
        while budget > 0 {
            let bytes = self.input.fill_buf()?;
            if bytes.is_empty() {
                return Ok(true);
            }
            let bytes = &bytes[..bytes.len().min(budget)];
            let newline = bytes.iter().position(|&byte| byte == b'\n');
            let len = newline.map_or(bytes.len(), |i| i + 1);
            if !self.skip_line && self.line.len() + len <= MAX_EVENT {
                self.line.extend_from_slice(&bytes[..len]);
            } else {
                self.skip_line = true;
                self.line.clear();
            }
            self.input.consume(len);
            budget -= len;
            if newline.is_some() {
                if !self.skip_line
                    && let Ok(event) = serde_json::from_slice::<Value>(&self.line)
                {
                    self.event(&event);
                }
                self.skip_line = false;
                self.line.clear();
            }
        }
        Ok(false)
    }

    fn event(&mut self, event: &Value) {
        let message = &event["message"];
        match event["type"].as_str() {
            Some("message_start") if message["role"] == "assistant" => {
                self.response = None;
                self.progress = "Preparing a reply…";
            }
            Some("tool_execution_start") => {
                self.response = None;
                self.progress = match event["toolName"].as_str() {
                    Some("read") => "Reading a file…",
                    Some("bash") => "Running a command…",
                    Some("edit" | "write") => "Updating a file…",
                    _ => "Using a tool…",
                };
            }
            Some("tool_execution_end") => self.progress = "Continuing after tool use…",
            Some("message_end") if message["role"] == "assistant" => {
                self.response = None;
                if matches!(
                    message["stopReason"].as_str(),
                    Some("error" | "aborted" | "length" | "toolUse")
                ) {
                    return;
                }
                if let Some(blocks) = message["content"].as_array() {
                    let mut response = String::new();
                    for block in blocks {
                        if block["type"] == "toolCall" {
                            return;
                        }
                        if block["type"] == "text" {
                            let Some(text) = block["text"].as_str() else {
                                return;
                            };
                            if response.len() + text.len() > MAX_REQUEST {
                                return;
                            }
                            response.push_str(text);
                        }
                    }
                    self.response = Some(response);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn partial_events_update_status_but_only_final_text_can_become_a_reply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events");
        let mut writer = File::create(&path).unwrap();
        let mut events = Events::new(File::open(path).unwrap());
        write!(
            writer,
            r#"{{"type":"tool_execution_start","toolName":"read""#
        )
        .unwrap();
        assert!(events.poll().unwrap());
        assert_eq!(events.progress, "Starting Pi…");
        writeln!(writer, r#", "args":{{"path":"private"}}}}"#).unwrap();
        assert!(events.poll().unwrap());
        assert_eq!(events.progress, "Reading a file…");
        assert!(events.response.is_none());
        writeln!(writer, r#"{{"type":"message_end","message":{{"role":"assistant","stopReason":"stop","content":[{{"type":"thinking","thinking":"private"}},{{"type":"text","text":"final"}}]}}}}"#).unwrap();
        assert!(events.poll().unwrap());
        assert_eq!(events.response.as_deref(), Some("final"));
    }
}
