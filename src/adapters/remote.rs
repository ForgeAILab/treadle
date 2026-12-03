use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemotePromptRule {
    pub pattern: String,
    pub kind: String,
    pub options: Vec<RemoteOption>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteOption {
    pub label: String,
    pub semantic: String,
    pub keys: String,
}
#[derive(Clone, Serialize)]
pub struct RemotePrompt {
    pub kind: String,
    pub prompt: String,
    pub options: Vec<RemoteOption>,
}
impl Adapter {
    pub fn remote_prompt(&self, lines: &[String]) -> Option<RemotePrompt> {
        crate::agent_screen::blocking_adapter(Some(self), lines)?;
        let full = lines;
        let lines = crate::agent_screen::dialog_region(self, lines);
        let prompt = lines.join("\n").trim().to_owned();
        let candidates: Vec<_> = self
            .remote_prompts
            .iter()
            .filter(|r| {
                regex::Regex::new(&r.pattern).is_ok_and(|r| {
                    r.find(&prompt)
                        .is_some_and(|m| m.start() == 0 && m.end() == prompt.len())
                })
            })
            .collect();
        if candidates.len() == 1 {
            let r = candidates[0];
            let normalized = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            if r.options.iter().all(|o| {
                normalized.contains(&o.label.split_whitespace().collect::<Vec<_>>().join(" "))
            }) {
                return Some(RemotePrompt {
                    kind: r.kind.clone(),
                    prompt,
                    options: r.options.clone(),
                });
            }
        }
        if !candidates.is_empty() || self.name != Some(AgentId::Codex) {
            return None;
        }
        let start = full
            .iter()
            .rposition(|line| line.trim() == "Would you like to run the following command?")?;
        let prompt = full[start..].join("\n").trim().to_owned();
        let menu: Vec<_> = lines
            .iter()
            .map(|l| l.trim().trim_start_matches('›').trim())
            .filter(|l| l.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .collect();
        if menu.len() != 3
            || menu[0] != "1. Yes, proceed (y)"
            || !menu[1].starts_with("2. Yes, and don't ask again for commands that start with `")
            || !menu[1].ends_with("` (p)")
            || menu[2] != "3. No, and tell Codex what to do differently (esc)"
            || !prompt.contains("Would you like to run the following command?")
            || !prompt.contains("Press enter to confirm or esc to cancel")
        {
            return None;
        }
        Some(RemotePrompt {
            kind: "permission".into(),
            prompt,
            options: menu
                .iter()
                .zip([("approve_once", "y"), ("select", "p"), ("deny", "\x1b")])
                .map(|(line, (semantic, keys))| RemoteOption {
                    label: line[3..].to_owned(),
                    semantic: semantic.into(),
                    keys: keys.into(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_observed_codex_dialogs_offer_options() {
        let adapter = Registry::default().get(AgentId::Codex).unwrap();
        let lines = include_str!("../../tests/data/dialog_regions/codex-approval.txt")
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let catalog = adapter.remote_prompt(&lines).unwrap();
        assert_eq!(catalog.options[0].semantic, "approve_once");
        assert_eq!(catalog.options[1].semantic, "select");
        assert_eq!(catalog.options[2].keys, "\x1b");
        let transcript = include_str!("../../tests/data/dialog_regions/codex-all-phrases-idle.txt")
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(adapter.remote_prompt(&transcript).is_none());
        let mut changed = lines;
        changed.push("4. Something else".into());
        assert!(adapter.remote_prompt(&changed).is_none());
    }
}
